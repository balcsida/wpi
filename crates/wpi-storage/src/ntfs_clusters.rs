//! New clusters for a data stream whose content got longer.
//!
//! The rest of this crate writes inside the clusters that a file has. The
//! packed content of a file that Windows stores compressed can grow by a
//! patch (see [`wof`](crate::wof)), so its stream gets clusters of its own
//! here. That changes two structures of the file system: the map of the
//! clusters that are in use, and the record of the file.

use std::io::{Read, Seek, SeekFrom, Write};

use ntfs::KnownNtfsFileRecordNumber;

use crate::ntfs_target::FileStorage;
use crate::ntfs_volume::{Located, Volume, read_range, write_range};
use crate::record::{ATTRIBUTE_DATA, FileRecord};
use crate::{Error, Result};

impl Volume {
    /// Gives the data stream `name` of a file the content `content`, in new
    /// clusters. `stream` tells where the stream is now.
    ///
    /// The steps are in an order that never leaves the file without its
    /// content. The new clusters are taken and filled first, then the record
    /// of the file names them, and only then the old ones are given back.
    /// When the writing stops half way, clusters stay taken that no file
    /// uses. They are lost until the volume is checked, with `chkdsk /f`.
    ///
    /// Nothing is written when the stream cannot move: [`Error::PackedWrite`]
    /// tells why. A map that does not show the clusters of the stream as in
    /// use is not trusted with new ones.
    pub(crate) fn replace_stream<T: Read + Write + Seek>(
        &self,
        fs: &mut T,
        stream: &Located,
        name: &str,
        path: &str,
        content: &[u8],
    ) -> Result<()> {
        let refuse = |reason| Error::PackedWrite {
            path: path.to_owned(),
            reason,
        };
        let FileStorage::Clusters { extents } = &stream.layout.storage else {
            return Err(refuse("its packed content is inside its record"));
        };
        let [record_position] = stream.records[..] else {
            return Err(refuse("its packed content is spread over several records"));
        };
        // A sparse stream counts its clusters in a way of its own.
        if stream.layout.sparse {
            return Err(refuse("its packed content is stored sparse"));
        }
        let cluster_size = u64::from(self.ntfs.cluster_size());
        let flush = |fs: &mut T| {
            fs.flush()
                .map_err(|source| Error::volume_io("flush", 0, source))
        };

        // The map has one bit for every cluster of the volume.
        let map_file = self
            .ntfs
            .file(fs, KnownNtfsFileRecordNumber::Bitmap as u64)?;
        let no_map = || Error::corrupt(0, "the volume has no map of its clusters");
        let map = self
            .stream(fs, &map_file, ATTRIBUTE_DATA, "")?
            .ok_or_else(no_map)?;
        let FileStorage::Clusters { extents: map_runs } = &map.layout.storage else {
            return Err(no_map());
        };
        let damaged_map = || Error::corrupt(0, "the map of the clusters of the volume is damaged");
        if map.layout.sparse || map.layout.initialized_size != map.layout.size {
            return Err(damaged_map());
        }
        let mut bits = read_range(fs, &map, "$Bitmap", 0, map.layout.size as usize)?;
        let clusters = (self.ntfs.size() / cluster_size).min(bits.len() as u64 * 8);
        let needed = (content.len() as u64).div_ceil(cluster_size);

        // The map has to show the boot sector and the clusters that the
        // stream has now as in use.
        let old: Vec<(u64, u64)> = extents
            .iter()
            .filter_map(|extent| {
                Some((
                    extent.volume_offset? / cluster_size,
                    extent.len / cluster_size,
                ))
            })
            .collect();
        let in_use = |cluster: u64| {
            let byte = bits.get((cluster / 8) as usize);
            cluster < clusters && byte.is_some_and(|byte| byte & 1 << (cluster % 8) != 0)
        };
        let mut known = old.iter().flat_map(|(first, count)| *first..first + count);
        if !in_use(0) || !known.all(in_use) {
            return Err(damaged_map());
        }
        // shortcut: the new content goes to one run of clusters, so a volume
        // whose free room is in small pieces is refused. Use several runs
        // when a real phone runs into that.
        let first = free_run(&bits, clusters, needed)
            .ok_or_else(|| refuse("the volume has no free room in one piece for it"))?;

        // The record is made ready before anything is written, because it
        // may have no room for the new run.
        let record_size = self.ntfs.file_record_size() as usize;
        let mut record = FileRecord::read(fs, record_position, record_size)?;
        let name: Vec<u8> = name.encode_utf16().flat_map(u16::to_le_bytes).collect();
        let attribute = record
            .find_attribute(ATTRIBUTE_DATA, &name)?
            .ok_or_else(|| Error::corrupt(record_position, "a data stream left its record"))?;
        let size = content.len() as u64;
        if !record.set_run(attribute, first, needed, cluster_size, size)? {
            return Err(refuse("its record has no room for more"));
        }

        let mut mark = |fs: &mut T, first: u64, count: u64, used: bool| {
            for cluster in first..first + count {
                let bit = 1u8 << (cluster % 8);
                let byte = &mut bits[(cluster / 8) as usize];
                *byte = if used { *byte | bit } else { *byte & !bit };
            }
            let changed = (first / 8) as usize..(first + count).div_ceil(8) as usize;
            match write_range(fs, map_runs, changed.start as u64, &bits[changed])? {
                None => Ok(()),
                Some(_) => Err(damaged_map()),
            }
        };
        mark(fs, first, needed, true)?;

        let position = first * cluster_size;
        let mut padded = content.to_vec();
        padded.resize((needed * cluster_size) as usize, 0);
        fs.seek(SeekFrom::Start(position))
            .and_then(|_| fs.write_all(&padded))
            .map_err(|source| Error::volume_io("write", position, source))?;
        flush(fs)?;

        record.write(fs)?;
        flush(fs)?;

        for (first, count) in old {
            mark(fs, first, count, false)?;
        }
        flush(fs)
    }
}

/// Finds `needed` clusters in a row that the map shows as free, among the
/// first `clusters` clusters. Returns the first of them.
fn free_run(bits: &[u8], clusters: u64, needed: u64) -> Option<u64> {
    let mut free = 0u64;
    for cluster in 0..clusters {
        let used = bits[(cluster / 8) as usize] & (1 << (cluster % 8)) != 0;
        free = if used { 0 } else { free + 1 };
        if free == needed && needed != 0 {
            return Some(cluster + 1 - needed);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::free_run;

    #[test]
    fn free_clusters_in_a_row_are_found() {
        // Clusters 0 to 3 and 6 are in use, and so is 15.
        let bits = [0b0100_1111, 0b1000_0000];
        assert_eq!(free_run(&bits, 16, 1), Some(4));
        assert_eq!(free_run(&bits, 16, 2), Some(4));
        assert_eq!(free_run(&bits, 16, 3), Some(7));
        assert_eq!(free_run(&bits, 16, 8), Some(7));
        assert_eq!(free_run(&bits, 16, 9), None);
        // What lies after the end of the volume is not free.
        assert_eq!(free_run(&bits, 10, 4), None);
        assert_eq!(free_run(&bits, 10, 3), Some(7));
        assert_eq!(free_run(&bits, 16, 0), None);
    }
}
