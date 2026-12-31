//! Files of an NTFS volume, read and patched in place.

use std::io::{self, Read, Seek, Write};
use std::ops::Range;

use wpi_patch::{PatchTarget, split_relative_path};

use crate::journal::JournalState;
use crate::ntfs_volume::{Located, PackedStream, Volume, check_readable, read_range, write_range};
use crate::record::FileRecord;
use crate::wof::{self, Packed};
use crate::{Error, Result};

/// The largest file that is read into memory as a whole.
const MAX_FILE_SIZE: u64 = 1 << 31;

/// How the system that used an NTFS volume last has left it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VolumeState {
    /// What the journal of the volume says.
    pub journal: JournalState,
    /// Whether the volume is marked as dirty, which makes Windows check it
    /// at the next start.
    pub dirty: bool,
}

impl VolumeState {
    /// Returns whether it is safe to write below the file system: the
    /// journal holds nothing that Windows would still apply, and no check of
    /// the volume is pending.
    pub fn is_clean(&self) -> bool {
        self.problem().is_none()
    }

    fn problem(&self) -> Option<&'static str> {
        match self.journal {
            JournalState::Unclean => Some("its journal holds changes that Windows still applies"),
            JournalState::Unknown => Some("its journal cannot be read"),
            JournalState::Clean | JournalState::Empty | JournalState::Idle if self.dirty => {
                Some("it is marked for a check")
            }
            JournalState::Clean | JournalState::Empty | JournalState::Idle => None,
        }
    }
}

/// A run of clusters of a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Extent {
    /// Offset in the file of the first byte of the run.
    pub file_offset: u64,
    /// Length of the run in bytes: a whole number of clusters.
    pub len: u64,
    /// Offset on the volume of the first byte of the run. `None` for a part
    /// of a sparse file that has no clusters and reads as zeros.
    pub volume_offset: Option<u64>,
}

/// Where the content of a file is stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileStorage {
    /// In the record of the file in the master file table, which small files
    /// are.
    Resident {
        /// Offset on the volume of the record.
        record_offset: u64,
        /// Size of the record in bytes.
        record_len: u64,
        /// Offset of the content in the record, after the update sequence of
        /// the record was removed. On the volume, the last two bytes of
        /// every 512 bytes of a record are kept elsewhere in the record.
        value_offset: u64,
    },
    /// In clusters of the volume.
    Clusters {
        /// The runs, in the order of the file. More than one run is a
        /// fragmented file.
        extents: Vec<Extent>,
    },
}

/// Where the content of a file lies on its NTFS volume, and how it is stored.
///
/// The content is the unnamed data stream. Alternate data streams cannot be
/// named in a path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileLayout {
    /// Number of the record of the file in the master file table.
    pub record_number: u64,
    /// Number of directory entries that name the file: its hard links, and
    /// the short 8.3 names that they have. Every name leads to the same
    /// content, so a change through one name shows through all of them.
    pub link_count: u16,
    /// Size of the file in bytes.
    pub size: u64,
    /// How much of the file was ever written. NTFS reads everything after it
    /// as zeros, whatever the clusters hold.
    pub initialized_size: u64,
    /// Whether NTFS stores the content compressed.
    pub compressed: bool,
    /// Whether NTFS stores the content encrypted (EFS).
    pub encrypted: bool,
    /// Whether the file is marked as sparse.
    pub sparse: bool,
    /// Where the content is.
    pub storage: FileStorage,
}

impl FileLayout {
    /// Returns whether the content is in the record of the file.
    pub fn is_resident(&self) -> bool {
        matches!(self.storage, FileStorage::Resident { .. })
    }

    /// The runs of clusters of the file. A resident file has none.
    pub fn extents(&self) -> &[Extent] {
        match &self.storage {
            FileStorage::Resident { .. } => &[],
            FileStorage::Clusters { extents } => extents,
        }
    }

    /// The byte ranges of the volume that a write to the file can change:
    /// its record when it is resident, or else its clusters. There are none
    /// for a file that Windows stores compressed: a write to it changes its
    /// packed content, which is in a data stream of its own.
    pub fn volume_ranges(&self) -> Vec<Range<u64>> {
        match &self.storage {
            FileStorage::Resident {
                record_offset,
                record_len,
                ..
            } => {
                let record = *record_offset..record_offset + record_len;
                vec![record]
            }
            FileStorage::Clusters { extents } => extents
                .iter()
                .filter_map(|extent| {
                    extent
                        .volume_offset
                        .map(|offset| offset..offset + extent.len)
                })
                .collect(),
        }
    }
}

/// The files of an NTFS volume as a [`PatchTarget`]: the MainOS partition of
/// a phone in Mass Storage mode, or an image of it.
///
/// On Windows the C# patches the files of the phone through the drive letter
/// that Windows gives the volume. Linux and macOS do not mount the volume in
/// a way that can be relied on, and an image is not mounted at all, so this
/// target works on the volume itself. It finds a file by its path, without
/// regard to case, and writes the new bytes straight to the clusters of the
/// file. Nothing else on the volume changes: no time stamp, no journal entry,
/// no change journal record. A file cannot grow or shrink.
///
/// Windows 10 Mobile stores most of its system files compressed as a whole
/// ("CompactOS"). Such a file is unpacked when it is read. A write stores the
/// chunks that it changes as they are, which makes the packed content
/// longer, so it moves to free clusters: the map of the clusters and the
/// record of the file change then, and nothing else. See `wof.rs`. The
/// writes between [`start_patching`](PatchTarget::start_patching) and
/// [`finish_patching`](PatchTarget::finish_patching) are done together at
/// the end, so that the content moves once and gets all of them or none.
///
/// `T` is the storage of the volume: a [`PartitionStream`](crate::PartitionStream),
/// a file with the image of the partition, or a `Cursor` over its bytes. It
/// has to start at the boot sector of the volume.
///
/// # What is refused
///
/// Reading and writing fail with a clear error instead of doing something
/// that could be wrong. The error is found with
/// [`Error::from_patch_error`]:
///
/// * A volume that is encrypted with BitLocker: [`Error::BitLocker`], from
///   [`new`](Self::new).
/// * A file whose content NTFS stores compressed ([`Error::Compressed`]) or
///   encrypted ([`Error::Encrypted`]).
/// * A write to a part of a sparse file that has no clusters
///   ([`Error::SparseRange`]), and a write past the initialised size of a
///   file ([`Error::BeyondInitializedSize`]). Both would need changes to the
///   file system structures.
/// * A path that leads through or to a reparse point, such as a junction or
///   a symbolic link ([`Error::ReparsePoint`]), a directory, and a file of
///   the file system itself like `$MFT` ([`Error::NotAFile`]).
/// * A file that Windows stores compressed with LZX
///   ([`Error::ReparsePoint`]), and a write to a compressed file whose packed
///   content cannot move ([`Error::PackedWrite`]): the volume has no free
///   clusters in one piece for it, or it is not told in one record. It does
///   not move on a volume that was not shut down cleanly either, whatever
///   was allowed.
/// * Any write to a volume that was not shut down cleanly
///   ([`Error::UncleanVolume`]), unless
///   [`allow_unclean_volume`](Self::allow_unclean_volume) was called. See
///   [`JournalState::Unclean`].
///
/// Small files, whose content is in a record of the file table, fragmented
/// files, files with an attribute list, files with alternate data streams
/// and files with several hard links are handled.
///
/// # Windows
///
/// Windows does not allow a write to the sectors of a volume that it has
/// mounted. [`PhoneDisk::open`](crate::PhoneDisk::open) dismounts the volumes
/// of the phone for that. To go through the drive letter of the volume, use
/// [`mounted_target`](crate::mounted_target).
///
/// ```
/// # fn patch(
/// #     disk: wpi_storage::FileDisk,
/// #     engine: &wpi_patch::PatchEngine,
/// # ) -> Result<(), Box<dyn std::error::Error>> {
/// use wpi_storage::{MassStorage, NtfsTarget};
///
/// let mut storage = MassStorage::new(disk);
/// let mut main_os = NtfsTarget::new(storage.partition_stream("MainOS")?)?;
/// engine.patch(&mut main_os, "SecureBootHack-MainOS")?;
/// # Ok(())
/// # }
/// ```
pub struct NtfsTarget<T> {
    fs: T,
    volume: Volume,
    state: VolumeState,
    allow_unclean: bool,
    /// The file whose patches are being written.
    pending: Option<Pending>,
}

/// The writes to a file that Windows stores compressed, which are kept until
/// the last one is known.
struct Pending {
    path: String,
    /// The offset and the bytes of every write so far.
    writes: Vec<(u64, Vec<u8>)>,
}

impl<T> std::fmt::Debug for NtfsTarget<T> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("NtfsTarget")
            .field("size", &self.volume.ntfs.size())
            .field("cluster_size", &self.volume.ntfs.cluster_size())
            .field("state", &self.state)
            .field("allow_unclean", &self.allow_unclean)
            .finish_non_exhaustive()
    }
}

impl<T: Read + Write + Seek> NtfsTarget<T> {
    /// Opens the NTFS volume that `fs` holds.
    ///
    /// Fails with [`Error::BitLocker`] when the volume is encrypted, and with
    /// [`Error::NotNtfs`] when it holds something else.
    pub fn new(mut fs: T) -> Result<Self> {
        let volume = Volume::open(&mut fs)?;
        let state = volume.state(&mut fs)?;
        Ok(NtfsTarget {
            fs,
            volume,
            state,
            allow_unclean: false,
            pending: None,
        })
    }

    /// Allows writing to a volume that was not shut down cleanly.
    ///
    /// Only do this when the user knows what it means. See
    /// [`JournalState::Unclean`].
    pub fn allow_unclean_volume(mut self, allow: bool) -> Self {
        self.allow_unclean = allow;
        self
    }

    /// How the volume was left.
    pub fn state(&self) -> VolumeState {
        self.state
    }

    /// Size of a cluster of the volume in bytes.
    pub fn cluster_size(&self) -> u32 {
        self.volume.ntfs.cluster_size()
    }

    /// Size of the volume in bytes, from its boot sector.
    pub fn size(&self) -> u64 {
        self.volume.ntfs.size()
    }

    /// Gives the storage back.
    pub fn into_inner(self) -> T {
        self.fs
    }

    /// Tells where the content of a file lies on the volume.
    ///
    /// Fails with [`wpi_patch::Error::FileNotFound`] when there is no such
    /// file. A compressed or encrypted file has a layout, although it can be
    /// neither read nor written.
    pub fn layout(&mut self, path: &str) -> wpi_patch::Result<FileLayout> {
        Ok(self.locate(path)?.layout)
    }

    /// Finds the file that a path names and the place of its content.
    fn locate(&mut self, path: &str) -> wpi_patch::Result<Located> {
        let components = split_relative_path(path)?;
        match self.volume.locate(&mut self.fs, path, &components) {
            Ok(Some(located)) => Ok(located),
            Ok(None) => Err(wpi_patch::Error::FileNotFound(path.to_owned())),
            Err(error) => Err(patch_error(path, error)),
        }
    }

    /// Writes inside a file whose place is known. The range was checked
    /// against the size of the file.
    fn write_located(
        &mut self,
        located: &Located,
        path: &str,
        offset: u64,
        bytes: &[u8],
    ) -> Result<()> {
        let layout = &located.layout;
        let end = offset + bytes.len() as u64;

        self.check_writable(layout, path)?;
        if bytes.is_empty() {
            return Ok(());
        }
        if let Some(packed) = &located.packed {
            return self.write_packed(layout.size, packed, path, &[(offset, bytes)]);
        }
        if end > layout.initialized_size {
            return Err(Error::BeyondInitializedSize {
                path: path.to_owned(),
                offset,
                len: bytes.len(),
                initialized_size: layout.initialized_size,
            });
        }

        match &layout.storage {
            FileStorage::Resident {
                record_offset,
                value_offset,
                ..
            } => {
                // The record is read again and written back as a whole, with
                // its update sequence put back in.
                let record_size = self.volume.ntfs.file_record_size() as usize;
                let mut record = FileRecord::read(&mut self.fs, *record_offset, record_size)?;
                let start = (*value_offset + offset) as usize;
                let place = record
                    .data
                    .get_mut(start..start + bytes.len())
                    .ok_or_else(|| {
                        Error::corrupt(*record_offset, "the content reaches past its record")
                    })?;
                place.copy_from_slice(bytes);
                record.write(&mut self.fs)?;
            }
            FileStorage::Clusters { extents } => {
                // Everything is checked before the first byte is written.
                if let Some(hole) = write_range(&mut self.fs, extents, offset, bytes)? {
                    return Err(Error::SparseRange {
                        path: path.to_owned(),
                        offset: hole,
                    });
                }
            }
        }
        self.fs
            .flush()
            .map_err(|source| Error::volume_io("flush", 0, source))
    }

    /// What stands against any write to a file.
    fn check_writable(&self, layout: &FileLayout, path: &str) -> Result<()> {
        if !self.allow_unclean
            && let Some(problem) = self.state.problem()
        {
            return Err(Error::UncleanVolume(problem));
        }
        check_readable(layout, path)
    }

    /// Reads the packed form of a file that Windows stores compressed.
    fn packed_stream(&mut self, packed: &PackedStream, path: &str) -> Result<Vec<u8>> {
        let size = packed.stream.layout.size;
        if size > MAX_FILE_SIZE {
            return Err(Error::FileTooLarge {
                path: path.to_owned(),
                size,
            });
        }
        read_range(&mut self.fs, &packed.stream, path, 0, size as usize)
    }

    /// Writes inside a file of `size` bytes that Windows stores compressed:
    /// each of `writes` is an offset and the bytes for it. The chunks that
    /// they change are stored as they are from then on, which makes the
    /// packed form longer, so it moves to free clusters. That happens once
    /// for all the writes, and before it nothing is written.
    fn write_packed(
        &mut self,
        size: u64,
        packed: &PackedStream,
        path: &str,
        writes: &[(u64, &[u8])],
    ) -> Result<()> {
        let stream = self.packed_stream(packed, path)?;
        let damaged = || damaged_packing(packed);
        let chunks = Packed::parse(&stream, size, packed.chunk_size).ok_or_else(damaged)?;
        let mut content = chunks.unpack().ok_or_else(damaged)?;
        // Bytes that the file has already need no write.
        let writes: Vec<(Range<usize>, &[u8])> = writes
            .iter()
            .map(|(offset, bytes)| (*offset as usize..*offset as usize + bytes.len(), *bytes))
            .filter(|(place, bytes)| content[place.clone()] != **bytes)
            .collect();
        if writes.is_empty() {
            return Ok(());
        }

        // Chunks that are stored as they are take the bytes where they lie.
        let layout = &packed.stream.layout;
        let plain: Option<Vec<u64>> = writes
            .iter()
            .map(|(place, _)| chunks.stored_plain(place).map(|at| at as u64))
            .collect();
        let in_place = plain.filter(|plain| {
            let written = |(at, (_, bytes)): (&u64, &(Range<usize>, &[u8]))| {
                at + bytes.len() as u64 <= layout.initialized_size
            };
            !layout.sparse && plain.iter().zip(&writes).all(written)
        });
        match (&layout.storage, in_place) {
            (FileStorage::Clusters { extents }, Some(plain)) => {
                for (at, (_, bytes)) in plain.into_iter().zip(&writes) {
                    if write_range(&mut self.fs, extents, at, bytes)?.is_some() {
                        return Err(damaged());
                    }
                }
            }
            _ => {
                // New clusters come from the map of the volume, which may
                // be behind its journal: that is not for the caller to allow.
                if let Some(problem) = self.state.problem() {
                    return Err(Error::UncleanVolume(problem));
                }
                let mut changed = Vec::new();
                for (place, bytes) in writes {
                    content[place.clone()].copy_from_slice(bytes);
                    changed.push(place);
                }
                let repacked = chunks.repack(&content, &changed);
                self.volume.replace_stream(
                    &mut self.fs,
                    &packed.stream,
                    wof::STREAM_NAME,
                    path,
                    &repacked,
                )?;
            }
        }
        self.fs
            .flush()
            .map_err(|source| Error::volume_io("flush", 0, source))
    }

    /// Writes inside a file, or keeps the write for later when the patches
    /// of this file are being written and Windows stores it compressed.
    fn write_or_keep(&mut self, path: &str, offset: u64, bytes: &[u8]) -> wpi_patch::Result<()> {
        let located = self.locate(path)?;
        let size = located.layout.size;
        let fits = u64::try_from(bytes.len())
            .ok()
            .and_then(|len| offset.checked_add(len))
            .is_some_and(|end| end <= size);
        if !fits {
            return Err(wpi_patch::Error::OutOfBounds {
                path: path.to_owned(),
                offset,
                len: bytes.len(),
                size,
            });
        }
        if located.packed.is_some()
            && let Some(pending) = &mut self.pending
            && pending.path == path
        {
            pending.writes.push((offset, bytes.to_vec()));
            return Ok(());
        }
        self.write_located(&located, path, offset, bytes)
            .map_err(|error| patch_error(path, error))
    }
}

/// The error for packed content that cannot be unpacked.
fn damaged_packing(packed: &PackedStream) -> Error {
    let position = packed.stream.records.first().copied().unwrap_or(0);
    Error::corrupt(position, "the compressed content of a file is damaged")
}

impl<T: Read + Write + Seek> PatchTarget for NtfsTarget<T> {
    fn exists(&mut self, path: &str) -> wpi_patch::Result<bool> {
        let components = split_relative_path(path)?;
        match self.volume.resolve(&mut self.fs, &components) {
            Ok(Some(file)) => Ok(!file.is_directory()),
            Ok(None) => Ok(false),
            Err(error) => Err(patch_error(path, error)),
        }
    }

    fn read(&mut self, path: &str) -> wpi_patch::Result<Vec<u8>> {
        let located = self.locate(path)?;
        let size = located.layout.size;
        if size > MAX_FILE_SIZE {
            let error = Error::FileTooLarge {
                path: path.to_owned(),
                size,
            };
            return Err(patch_error(path, error));
        }
        let Some(packed) = &located.packed else {
            return read_range(&mut self.fs, &located, path, 0, size as usize)
                .map_err(|error| patch_error(path, error));
        };
        self.packed_stream(packed, path)
            .and_then(|stream| {
                Packed::parse(&stream, size, packed.chunk_size)
                    .and_then(|chunks| chunks.unpack())
                    .ok_or_else(|| damaged_packing(packed))
            })
            .map_err(|error| patch_error(path, error))
    }

    fn start_patching(&mut self, path: &str) -> wpi_patch::Result<()> {
        self.pending = Some(Pending {
            path: path.to_owned(),
            writes: Vec::new(),
        });
        Ok(())
    }

    fn write_at(&mut self, path: &str, offset: u64, bytes: &[u8]) -> wpi_patch::Result<()> {
        let written = self.write_or_keep(path, offset, bytes);
        // After a write that failed, the ones that were kept are not done.
        if written.is_err() {
            self.pending = None;
        }
        written
    }

    fn finish_patching(&mut self, path: &str) -> wpi_patch::Result<()> {
        let Some(Pending {
            path: pending,
            writes,
        }) = self.pending.take()
        else {
            return Ok(());
        };
        if writes.is_empty() || pending != path {
            return Ok(());
        }
        let located = self.locate(path)?;
        let Some(packed) = &located.packed else {
            return Ok(());
        };
        let writes: Vec<(u64, &[u8])> = writes
            .iter()
            .map(|(offset, bytes)| (*offset, bytes.as_slice()))
            .collect();
        self.check_writable(&located.layout, path)
            .and_then(|()| self.write_packed(located.layout.size, packed, path, &writes))
            .map_err(|error| patch_error(path, error))
    }
}

/// An error of this crate inside the error type of the patch engine.
fn patch_error(path: &str, error: Error) -> wpi_patch::Error {
    wpi_patch::Error::Io {
        path: path.to_owned(),
        source: io::Error::from(error),
    }
}
