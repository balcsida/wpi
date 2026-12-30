//! Reading the structures of an NTFS volume: finding a file by its path, and
//! finding the clusters of its content.
//!
//! The `ntfs` crate reads the boot sector, finds the records of the file
//! table, walks the attributes of a record and decodes their runs. What it
//! does not do, or not on the volumes of a phone, is done here:
//!
//! * The directory index. The crate takes the block numbers of an index as
//!   cluster numbers. MainOS has clusters of 16 KiB and index blocks of
//!   4 KiB, and then NTFS counts the blocks in units of 512 bytes, so the
//!   crate fails in every directory that is larger than its record.
//! * The pieces of an attribute that is spread over several records.
//! * The initialised size of an attribute, and the journal.

use std::cmp::Ordering;
use std::io::{Read, Seek, SeekFrom, Write};

use ntfs::attribute_value::NtfsAttributeValue;
use ntfs::structured_values::{NtfsAttributeList, NtfsFileAttributeFlags, NtfsVolumeFlags};
use ntfs::{
    KnownNtfsFileRecordNumber, Ntfs, NtfsAttribute, NtfsAttributeType, NtfsError, NtfsFile,
    NtfsFileFlags,
};

use crate::disk::SECTOR_SIZE;
use crate::journal::{JournalState, journal_state};
use crate::layout::VolumeKind;
use crate::ntfs_target::{Extent, FileLayout, FileStorage, VolumeState};
use crate::record::{
    ATTRIBUTE_DATA, ATTRIBUTE_INDEX_ALLOCATION, ATTRIBUTE_INDEX_ROOT, ATTRIBUTE_REPARSE_POINT,
    AttributeForm, AttributeHeader, FileRecord, remove_fixups, u16_at, u32_at, u64_at,
};
use crate::{Error, Result, wof};

/// The first record of the file table that is not a file of the file system
/// itself, or kept free for one.
const FIRST_USER_RECORD: u64 = 16;

/// Size of the table of upper case characters: one for each UTF-16 code unit.
const UPCASE_SIZE: u64 = 0x2_0000;

/// The unit of the block numbers of an index whose blocks are smaller than a
/// cluster.
const INDEX_BLOCK_UNIT: u64 = 0x200;

/// How deep a directory index may be. A real one has three or four levels.
const MAX_INDEX_DEPTH: usize = 16;

/// The largest index block that is read. Windows uses 4 KiB.
const MAX_INDEX_BLOCK_SIZE: usize = 0x1_0000;

/// The name of the index of a directory over the names of its files.
const DIRECTORY_INDEX: &str = "$I30";

/// An attribute of a file with all its pieces: where it is stored, and its
/// value when that is in the record.
pub(crate) struct Located {
    pub(crate) layout: FileLayout,
    /// The value of a resident attribute, which was read with its record.
    pub(crate) resident: Option<Vec<u8>>,
    /// Position of the record of every piece of the attribute.
    pub(crate) records: Vec<u64>,
    /// For the content of a file that Windows stores compressed as a whole:
    /// its packed form. The content itself has no clusters then.
    pub(crate) packed: Option<PackedStream>,
}

/// The packed content of a file, see [`wof`].
pub(crate) struct PackedStream {
    /// Size of the chunks that are packed one by one.
    pub(crate) chunk_size: usize,
    /// The data stream that holds them.
    pub(crate) stream: Box<Located>,
}

/// An open NTFS volume.
pub(crate) struct Volume {
    pub(crate) ntfs: Ntfs,
    /// The upper case form of every UTF-16 code unit, from `$UpCase`. NTFS
    /// compares names with the table of the volume, not with Unicode.
    upcase: Vec<u16>,
}

impl Volume {
    /// Reads the boot sector and the table of upper case characters.
    pub(crate) fn open<T: Read + Seek>(fs: &mut T) -> Result<Self> {
        let mut boot_sector = [0u8; SECTOR_SIZE];
        fs.seek(SeekFrom::Start(0))
            .and_then(|_| fs.read_exact(&mut boot_sector))
            .map_err(|source| Error::volume_io("read", 0, source))?;
        match VolumeKind::of(&boot_sector) {
            VolumeKind::Ntfs => {}
            VolumeKind::BitLocker => return Err(Error::BitLocker),
            VolumeKind::Fat => return Err(Error::NotNtfs("it holds a FAT file system".to_owned())),
            VolumeKind::Unknown => {
                return Err(Error::NotNtfs(
                    "its boot sector does not name NTFS".to_owned(),
                ));
            }
        }

        let ntfs = Ntfs::new(fs).map_err(|error| match error {
            NtfsError::Io(_) => Error::Ntfs(error),
            // Everything else is a field of the boot sector that is not right.
            other => Error::NotNtfs(other.to_string()),
        })?;
        let mut volume = Volume {
            ntfs,
            upcase: Vec::new(),
        };

        let upcase_file = volume
            .ntfs
            .file(fs, KnownNtfsFileRecordNumber::UpCase as u64)?;
        let table = volume.stream(fs, &upcase_file, ATTRIBUTE_DATA, "")?;
        let table = table.filter(|table| table.layout.size == UPCASE_SIZE);
        let Some(table) = table else {
            return Err(Error::corrupt(
                record_position(&upcase_file)?,
                "the table of upper case characters has a wrong size",
            ));
        };
        let bytes = read_range(fs, &table, "$UpCase", 0, UPCASE_SIZE as usize)?;
        let (pairs, _) = bytes.as_chunks::<2>();
        volume.upcase = pairs.iter().map(|pair| u16::from_le_bytes(*pair)).collect();
        Ok(volume)
    }

    /// Tells how the volume was left.
    pub(crate) fn state<T: Read + Seek>(&self, fs: &mut T) -> Result<VolumeState> {
        let dirty = self
            .ntfs
            .volume_info(fs)?
            .flags()
            .contains(NtfsVolumeFlags::IS_DIRTY);
        // A journal that cannot be read is not an error here: the volume can
        // still be read, and a write is refused.
        let journal = self.journal_state(fs).unwrap_or(JournalState::Unknown);
        Ok(VolumeState { journal, dirty })
    }

    fn journal_state<T: Read + Seek>(&self, fs: &mut T) -> Result<JournalState> {
        let log_file = self
            .ntfs
            .file(fs, KnownNtfsFileRecordNumber::LogFile as u64)?;
        let Some(journal) = self.stream(fs, &log_file, ATTRIBUTE_DATA, "")? else {
            return Ok(JournalState::Unknown);
        };
        let size = journal.layout.size;
        Ok(journal_state(size, &mut |offset, len| {
            let inside = offset
                .checked_add(len as u64)
                .is_some_and(|end| end <= size);
            if !inside {
                return None;
            }
            read_range(fs, &journal, "$LogFile", offset, len).ok()
        }))
    }

    fn upper(&self, unit: u16) -> u16 {
        self.upcase.get(usize::from(unit)).copied().unwrap_or(unit)
    }

    /// Compares a name with the name in an index entry as NTFS does: by the
    /// upper case forms of their UTF-16 code units.
    fn compare_names(&self, name: &[u16], key_name: &[u8]) -> Ordering {
        let wanted = name.iter().map(|unit| self.upper(*unit));
        let (pairs, _) = key_name.as_chunks::<2>();
        let found = pairs
            .iter()
            .map(|pair| self.upper(u16::from_le_bytes(*pair)));
        wanted.cmp(found)
    }

    /// Finds the file that a path names and the place of its content.
    /// Returns `None` when there is no such file.
    pub(crate) fn locate<T: Read + Seek>(
        &self,
        fs: &mut T,
        path: &str,
        components: &[&str],
    ) -> Result<Option<Located>> {
        let Some(file) = self.resolve(fs, components)? else {
            return Ok(None);
        };
        if file.is_directory() {
            return Err(Error::NotAFile(path.to_owned()));
        }
        let content = self.stream(fs, &file, ATTRIBUTE_DATA, "")?;
        // A file without content has no data attribute at all on some volumes.
        let mut content = content.unwrap_or_else(|| Located {
            layout: empty_layout(&file),
            resident: None,
            records: Vec::new(),
            packed: None,
        });
        if is_reparse_point(&file)? {
            // Only a file that Windows stores compressed is read. Where a
            // link or a junction leads is not looked up.
            let packed = self.packed(fs, &file)?;
            content.packed = Some(packed.ok_or_else(|| Error::ReparsePoint(path.to_owned()))?);
        }
        Ok(Some(content))
    }

    /// The packed content of a file that is a reparse point. Returns `None`
    /// when it is not a file that [`wof`] reads.
    fn packed<T: Read + Seek>(&self, fs: &mut T, file: &NtfsFile) -> Result<Option<PackedStream>> {
        /// More than a reparse point of the Windows Overlay Filter has.
        const MAX_REPARSE_POINT: u64 = 0x400;

        let Some(point) = self.stream(fs, file, ATTRIBUTE_REPARSE_POINT, "")? else {
            return Ok(None);
        };
        let len = point.layout.size.min(MAX_REPARSE_POINT) as usize;
        let point = read_range(fs, &point, "the reparse point", 0, len)?;
        let Some(chunk_size) = wof::chunk_size(&point) else {
            return Ok(None);
        };
        let stream = self.stream(fs, file, ATTRIBUTE_DATA, wof::STREAM_NAME)?;
        Ok(stream.map(|stream| PackedStream {
            chunk_size,
            stream: Box::new(stream),
        }))
    }

    /// Walks a path from the root directory. Returns `None` when a component
    /// does not exist.
    pub(crate) fn resolve<'n, T: Read + Seek>(
        &'n self,
        fs: &mut T,
        components: &[&str],
    ) -> Result<Option<NtfsFile<'n>>> {
        let mut current = self.ntfs.root_directory(fs)?;
        for (depth, component) in components.iter().enumerate() {
            if !current.is_directory() {
                // A file in the middle of the path.
                return Ok(None);
            }
            // What a junction or a mounted folder leads to is not on this
            // volume, or not where the path says.
            if is_reparse_point(&current)? {
                return Err(Error::ReparsePoint(components[..depth].join("\\")));
            }

            let Some(reference) = self.find_in_directory(fs, &current, component)? else {
                return Ok(None);
            };
            let number = reference & 0xFFFF_FFFF_FFFF;
            let sequence = (reference >> 48) as u16;
            if number < FIRST_USER_RECORD {
                return Err(Error::NotAFile(components[..=depth].join("\\")));
            }
            let next = self.ntfs.file(fs, number)?;
            // A directory entry that outlived its file names a record that
            // is free, or that belongs to another file by now.
            if !next.flags().contains(NtfsFileFlags::IN_USE) || next.sequence_number() != sequence {
                return Err(Error::corrupt(
                    record_position(&next)?,
                    format!(
                        "the directory entry \"{component}\" names a record that is not its file"
                    ),
                ));
            }
            current = next;
        }
        Ok(Some(current))
    }

    /// Looks a name up in the index of a directory. Returns the reference to
    /// the file: its record number, and its sequence number in the upper 16
    /// bits.
    fn find_in_directory<T: Read + Seek>(
        &self,
        fs: &mut T,
        directory: &NtfsFile,
        name: &str,
    ) -> Result<Option<u64>> {
        let position = record_position(directory)?;
        let corrupt = |reason: &str| Error::corrupt(position, reason);
        let name: Vec<u16> = name.encode_utf16().collect();

        // The first node of the index is in the record of the directory.
        let root = self
            .stream(fs, directory, ATTRIBUTE_INDEX_ROOT, DIRECTORY_INDEX)?
            .and_then(|root| root.resident)
            .ok_or_else(|| corrupt("the directory has no index"))?;
        let block_size = u32_at(&root, 0x08).ok_or_else(|| corrupt("the index is too short"))?;
        let block_size = block_size as usize;
        let mut node = index_entries(&root, 0x10).ok_or_else(|| corrupt("the index is damaged"))?;

        // The other nodes are blocks of an attribute of their own, which is
        // only looked for when the search has to go there.
        let mut blocks: Option<Located> = None;
        for _ in 0..MAX_INDEX_DEPTH {
            let block_number = match self.search_node(&node, &name) {
                Some(Step::Found(reference)) => return Ok(Some(reference)),
                Some(Step::Missing) => return Ok(None),
                Some(Step::Descend(block_number)) => block_number,
                None => return Err(corrupt("an index node of the directory is damaged")),
            };

            if blocks.is_none() {
                blocks = self.stream(fs, directory, ATTRIBUTE_INDEX_ALLOCATION, DIRECTORY_INDEX)?;
            }
            let Some(blocks) = &blocks else {
                return Err(corrupt(
                    "the index refers to blocks that the directory has not",
                ));
            };
            if !block_size.is_power_of_two()
                || !(0x200..=MAX_INDEX_BLOCK_SIZE).contains(&block_size)
            {
                return Err(corrupt("the index has a wrong block size"));
            }
            // Blocks that are smaller than a cluster are numbered in units
            // of 512 bytes, others in clusters.
            let cluster_size = u64::from(self.ntfs.cluster_size());
            let unit = if cluster_size <= block_size as u64 {
                cluster_size
            } else {
                INDEX_BLOCK_UNIT
            };
            let offset = block_number
                .checked_mul(unit)
                .filter(|offset| {
                    offset
                        .checked_add(block_size as u64)
                        .is_some_and(|end| end <= blocks.layout.size)
                })
                .ok_or_else(|| corrupt("the index refers to a block outside the directory"))?;

            let mut block = read_range(fs, blocks, DIRECTORY_INDEX, offset, block_size)?;
            if block.get(..4) != Some(b"INDX") {
                return Err(corrupt(
                    "an index block does not start with the signature INDX",
                ));
            }
            remove_fixups(&mut block, position)?;
            if u64_at(&block, 0x10) != Some(block_number) {
                return Err(corrupt("an index block is not the one that was asked for"));
            }
            node = index_entries(&block, 0x18)
                .ok_or_else(|| corrupt("an index block of the directory is damaged"))?;
        }
        Err(corrupt("the index of the directory is too deep"))
    }

    /// Searches one node of a directory index. Returns `None` when the node
    /// is damaged.
    fn search_node(&self, entries: &[u8], name: &[u16]) -> Option<Step> {
        const HAS_SUBNODE: u16 = 1;
        const LAST_ENTRY: u16 = 2;

        let mut offset = 0usize;
        loop {
            let entry = entries.get(offset..)?;
            let length = u16_at(entry, 0x08)? as usize;
            let key_length = u16_at(entry, 0x0A)? as usize;
            let flags = u16_at(entry, 0x0C)?;
            let entry = entry.get(..length).filter(|_| length >= 0x10)?;
            // The number of the block with the smaller names is the last
            // field of an entry.
            let descend = || -> Option<Step> {
                if flags & HAS_SUBNODE == 0 {
                    return Some(Step::Missing);
                }
                let block_number = u64_at(entry, length.checked_sub(8)?)?;
                Some(Step::Descend(block_number))
            };
            if flags & LAST_ENTRY != 0 {
                return descend();
            }

            // The key is the file name attribute of the file.
            let key = entry.get(0x10..0x10 + key_length)?;
            let name_length = usize::from(*key.get(0x40)?);
            let key_name = key.get(0x42..0x42 + 2 * name_length)?;
            match self.compare_names(name, key_name) {
                Ordering::Equal => return Some(Step::Found(u64_at(entry, 0)?)),
                Ordering::Less => return descend(),
                Ordering::Greater => offset += length,
            }
        }
    }

    /// Finds an attribute of a file by its type and name, with all its
    /// pieces. Returns `None` when the file has no such attribute.
    pub(crate) fn stream<T: Read + Seek>(
        &self,
        fs: &mut T,
        file: &NtfsFile,
        ty: u32,
        name: &str,
    ) -> Result<Option<Located>> {
        let ntfs = &self.ntfs;
        let record_size = ntfs.file_record_size() as usize;
        let number = file.file_record_number();
        let name: Vec<u8> = name.encode_utf16().flat_map(u16::to_le_bytes).collect();
        let base = FileRecord::read(fs, record_position(file)?, record_size)?;

        let mut pieces = Vec::new();
        let mut list = None;
        for attribute in file.attributes_raw() {
            let attribute = attribute?;
            if matches!(attribute.ty(), Ok(NtfsAttributeType::AttributeList)) {
                list = Some(attribute);
            } else if attribute_type(&attribute) == Some(ty) {
                pieces.extend(piece(fs, &base, &attribute, ty, &name)?);
            }
        }

        // A file with many or large attributes has them in several records,
        // and a list that names them all, also those of the first record.
        // One attribute can be spread over them. The crate does not join a
        // piece in the first record with the pieces in the others, so the
        // list is walked here.
        if let Some(list) = list {
            pieces.clear();
            let list = list.structured_value::<_, NtfsAttributeList>(fs)?;
            let mut entries = list.entries();
            while let Some(entry) = entries.next(fs) {
                let entry = entry?;
                if !entry.ty().is_ok_and(|entry_ty| entry_ty as u32 == ty) {
                    continue;
                }
                let holder = entry.base_file_reference().file_record_number();
                if holder == number {
                    let attribute = entry.to_attribute(file)?;
                    pieces.extend(piece(fs, &base, &attribute, ty, &name)?);
                } else {
                    let extension = entry.to_file(ntfs, fs)?;
                    let record = FileRecord::read(fs, record_position(&extension)?, record_size)?;
                    let belongs = extension.flags().contains(NtfsFileFlags::IN_USE)
                        && record.base_record_number() == number;
                    if !belongs {
                        return Err(Error::corrupt(
                            record.position,
                            "the attribute list names a record that does not belong to the file",
                        ));
                    }
                    let attribute = entry.to_attribute(&extension)?;
                    pieces.extend(piece(fs, &record, &attribute, ty, &name)?);
                }
            }
        }

        let lowest_vcn = |piece: &Piece| match piece.header.form {
            AttributeForm::NonResident { lowest_vcn, .. } => lowest_vcn,
            AttributeForm::Resident { .. } => 0,
        };
        pieces.sort_by_key(lowest_vcn);
        let Some(first) = pieces.first() else {
            return Ok(None);
        };

        let records = pieces.iter().map(|piece| piece.record_position).collect();
        let mut layout = empty_layout(file);
        layout.compressed = first.header.is_compressed();
        layout.encrypted = first.header.is_encrypted();
        layout.sparse = first.header.is_sparse();
        let corrupt = |reason: &str| Error::corrupt(first.record_position, reason);

        match first.header.form {
            AttributeForm::Resident {
                value_start,
                value_length,
            } => {
                if pieces.len() != 1 {
                    return Err(corrupt("an attribute is resident and in several pieces"));
                }
                layout.size = value_length as u64;
                layout.initialized_size = layout.size;
                layout.storage = FileStorage::Resident {
                    record_offset: first.record_position,
                    record_len: record_size as u64,
                    value_offset: value_start as u64,
                };
                Ok(Some(Located {
                    layout,
                    resident: first.value.clone(),
                    records,
                    packed: None,
                }))
            }
            AttributeForm::NonResident {
                data_size,
                initialized_size,
                ..
            } => {
                let cluster_size = u64::from(ntfs.cluster_size());
                let mut extents = Vec::new();
                let mut next_vcn = 0u64;
                for piece in &pieces {
                    let AttributeForm::NonResident {
                        lowest_vcn,
                        highest_vcn,
                        ..
                    } = piece.header.form
                    else {
                        return Err(corrupt("an attribute is both resident and in clusters"));
                    };
                    if lowest_vcn != next_vcn {
                        return Err(corrupt(
                            "the pieces of an attribute do not follow each other",
                        ));
                    }
                    for (volume_offset, len) in &piece.runs {
                        let file_offset = next_vcn.checked_mul(cluster_size);
                        let on_volume = volume_offset.is_none_or(|offset| {
                            offset
                                .checked_add(*len)
                                .is_some_and(|end| end <= ntfs.size())
                        });
                        let valid = *len != 0 && len % cluster_size == 0 && on_volume;
                        let (Some(file_offset), true) = (file_offset, valid) else {
                            return Err(corrupt("a run of an attribute is not on the volume"));
                        };
                        extents.push(Extent {
                            file_offset,
                            len: *len,
                            volume_offset: *volume_offset,
                        });
                        next_vcn += len / cluster_size;
                    }
                    // An attribute without clusters has -1 here.
                    if highest_vcn.wrapping_add(1) != next_vcn {
                        return Err(corrupt("the runs of an attribute do not match its header"));
                    }
                }
                let mapped = next_vcn.saturating_mul(cluster_size);
                if initialized_size > data_size || data_size > mapped {
                    return Err(corrupt("the sizes of an attribute do not fit its clusters"));
                }
                layout.size = data_size;
                layout.initialized_size = initialized_size;
                layout.storage = FileStorage::Clusters { extents };
                Ok(Some(Located {
                    layout,
                    resident: None,
                    records,
                    packed: None,
                }))
            }
        }
    }
}

/// Where a search in a node of a directory index goes on.
enum Step {
    /// The name is in this node, with this reference to its file.
    Found(u64),
    /// The name is not in the directory.
    Missing,
    /// The name can only be in the block with this number.
    Descend(u64),
}

/// The entries of an index node. `header` is the offset of the node header:
/// 0x10 in an index root, 0x18 in an index block.
fn index_entries(node: &[u8], header: usize) -> Option<Vec<u8>> {
    let start = header.checked_add(u32_at(node, header)? as usize)?;
    let end = header.checked_add(u32_at(node, header + 4)? as usize)?;
    Some(node.get(start..end)?.to_vec())
}

/// The layout of a file without content.
fn empty_layout(file: &NtfsFile) -> FileLayout {
    FileLayout {
        record_number: file.file_record_number(),
        link_count: file.hard_link_count(),
        size: 0,
        initialized_size: 0,
        compressed: false,
        encrypted: false,
        sparse: false,
        storage: FileStorage::Clusters {
            extents: Vec::new(),
        },
    }
}

/// Position of the record of a file on the volume.
fn record_position(file: &NtfsFile) -> Result<u64> {
    file.position()
        .value()
        .map(|position| position.get())
        .ok_or_else(|| Error::corrupt(0, "a file record without a position"))
}

fn is_reparse_point(file: &NtfsFile) -> Result<bool> {
    Ok(file
        .info()?
        .file_attributes()
        .contains(NtfsFileAttributeFlags::REPARSE_POINT))
}

/// The type of an attribute as a number, when the crate knows the type.
fn attribute_type(attribute: &NtfsAttribute) -> Option<u32> {
    attribute.ty().ok().map(|ty| ty as u32)
}

/// One piece of an attribute: all of it, or what one record of a file with
/// an attribute list holds.
struct Piece {
    record_position: u64,
    header: AttributeHeader,
    /// The runs of a non-resident piece: position on the volume, or `None`
    /// for a hole, and length in bytes.
    runs: Vec<(Option<u64>, u64)>,
    /// The value of a resident piece.
    value: Option<Vec<u8>>,
}

/// Reads what is needed of an attribute that the `ntfs` crate has found.
/// Returns `None` when it is not the attribute with this type and name.
fn piece<T: Read + Seek>(
    fs: &mut T,
    record: &FileRecord,
    attribute: &NtfsAttribute,
    ty: u32,
    name: &[u8],
) -> Result<Option<Piece>> {
    let offset = attribute
        .position()
        .value()
        .and_then(|position| position.get().checked_sub(record.position))
        .and_then(|offset| usize::try_from(offset).ok())
        .ok_or_else(|| Error::corrupt(record.position, "an attribute outside its record"))?;
    let header = record.attribute(offset)?;
    if header.ty != ty || header.name != name {
        return Ok(None);
    }

    let (runs, value) = match &header.form {
        AttributeForm::Resident {
            value_start,
            value_length,
        } => {
            let value = record.data[*value_start..value_start + value_length].to_vec();
            (Vec::new(), Some(value))
        }
        AttributeForm::NonResident { .. } => {
            let NtfsAttributeValue::NonResident(value) = attribute.value(fs)? else {
                return Err(Error::corrupt(
                    record.position,
                    "a non-resident attribute without runs",
                ));
            };
            let mut runs = Vec::new();
            for run in value.data_runs() {
                let run = run?;
                let position = run.data_position().value().map(|position| position.get());
                runs.push((position, run.allocated_size()));
            }
            (runs, None)
        }
    };
    Ok(Some(Piece {
        record_position: record.position,
        header,
        runs,
        value,
    }))
}

/// Refuses content that is stored in a form that cannot be read here.
pub(crate) fn check_readable(layout: &FileLayout, path: &str) -> Result<()> {
    if layout.encrypted {
        return Err(Error::Encrypted(path.to_owned()));
    }
    // Resident content is never stored compressed, whatever its flags say.
    if layout.compressed && !layout.is_resident() {
        return Err(Error::Compressed(path.to_owned()));
    }
    Ok(())
}

/// The parts of the runs that cover the bytes `start..end` of a file.
pub(crate) fn pieces_of(extents: &[Extent], start: u64, end: u64) -> Vec<Extent> {
    extents
        .iter()
        .filter_map(|extent| {
            let piece_start = start.max(extent.file_offset);
            let piece_end = end.min(extent.file_offset + extent.len);
            (piece_start < piece_end).then(|| Extent {
                file_offset: piece_start,
                len: piece_end - piece_start,
                volume_offset: extent
                    .volume_offset
                    .map(|offset| offset + (piece_start - extent.file_offset)),
            })
        })
        .collect()
}

/// Reads `len` bytes of an attribute at `offset`. The range has to be inside
/// its size.
pub(crate) fn read_range<T: Read + Seek>(
    fs: &mut T,
    located: &Located,
    path: &str,
    offset: u64,
    len: usize,
) -> Result<Vec<u8>> {
    let layout = &located.layout;
    check_readable(layout, path)?;

    let mut content = Vec::new();
    content
        .try_reserve_exact(len)
        .map_err(|_| Error::FileTooLarge {
            path: path.to_owned(),
            size: layout.size,
        })?;
    content.resize(len, 0);
    let end = offset + len as u64;

    match &layout.storage {
        FileStorage::Resident { record_offset, .. } => {
            let value = located.resident.as_deref().unwrap_or_default();
            let part = value.get(offset as usize..end as usize).ok_or_else(|| {
                Error::corrupt(*record_offset, "the content reaches past its record")
            })?;
            content.copy_from_slice(part);
        }
        FileStorage::Clusters { extents } => {
            // What lies after the initialised size reads as zeros, and so
            // does a hole of a sparse file.
            let initialized_end = end.min(layout.initialized_size);
            for piece in pieces_of(extents, offset, initialized_end) {
                let Some(position) = piece.volume_offset else {
                    continue;
                };
                let start = (piece.file_offset - offset) as usize;
                let place = &mut content[start..start + piece.len as usize];
                fs.seek(SeekFrom::Start(position))
                    .and_then(|_| fs.read_exact(place))
                    .map_err(|source| Error::volume_io("read", position, source))?;
            }
        }
    }
    Ok(content)
}

/// Writes `bytes` at `offset` of an attribute with these runs. The range has
/// to be inside its initialised size. Nothing is written when a part of it
/// has no clusters: the offset of that part comes back then.
pub(crate) fn write_range<T: Write + Seek>(
    fs: &mut T,
    extents: &[Extent],
    offset: u64,
    bytes: &[u8],
) -> Result<Option<u64>> {
    let pieces = pieces_of(extents, offset, offset + bytes.len() as u64);
    if let Some(hole) = pieces.iter().find(|piece| piece.volume_offset.is_none()) {
        return Ok(Some(hole.file_offset));
    }
    for piece in pieces {
        let Some(position) = piece.volume_offset else {
            continue;
        };
        let start = (piece.file_offset - offset) as usize;
        let data = &bytes[start..start + piece.len as usize];
        fs.seek(SeekFrom::Start(position))
            .and_then(|_| fs.write_all(data))
            .map_err(|source| Error::volume_io("write", position, source))?;
    }
    Ok(None)
}
