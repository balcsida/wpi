//! A small NTFS volume that is built by hand, for the tests.
//!
//! It has what a reader needs and no more: the boot sector, a master file
//! table, the journal, the volume information, the table of upper case
//! characters, and directories whose index fits in their record. Nothing
//! here uses the code under test, so that the two do not share a mistake.

use std::collections::BTreeMap;

/// Size of a cluster of the volume.
pub(crate) const CLUSTER: usize = 0x1000;
/// Size of a record of the master file table.
pub(crate) const RECORD: usize = 0x400;
/// Record number of the root directory.
pub(crate) const ROOT: u64 = 5;
/// Number of clusters of the volume.
pub(crate) const VOLUME_CLUSTERS: usize = 0x200;

/// The cluster with the map of the clusters that are in use.
pub(crate) const MAP_CLUSTER: u64 = 1;
// The journal is long enough for its restart pages and the copies of its
// last page.
const LOG_CLUSTER: u64 = 4;
const LOG_CLUSTERS: u64 = 0x24;
const UPCASE_CLUSTER: u64 = 40;
const UPCASE_CLUSTERS: u64 = 32;
const MFT_CLUSTER: u64 = 72;
const MFT_RECORDS: usize = 128;
const FIRST_FREE_CLUSTER: u64 = 104;
const FIRST_FREE_RECORD: u64 = 24;

const TYPE_STANDARD_INFORMATION: u32 = 0x10;
const TYPE_ATTRIBUTE_LIST: u32 = 0x20;
const TYPE_FILE_NAME: u32 = 0x30;
const TYPE_VOLUME_INFORMATION: u32 = 0x70;
const TYPE_DATA: u32 = 0x80;
const TYPE_INDEX_ROOT: u32 = 0x90;
const TYPE_INDEX_ALLOCATION: u32 = 0xA0;
const TYPE_REPARSE_POINT: u32 = 0xC0;

/// The flags of an attribute.
pub(crate) const COMPRESSED: u16 = 0x0001;
pub(crate) const ENCRYPTED: u16 = 0x4000;
pub(crate) const SPARSE: u16 = 0x8000;

/// File attribute of a reparse point.
pub(crate) const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
/// File attribute of a sparse file.
const FILE_ATTRIBUTE_SPARSE: u32 = 0x0200;

/// How the Windows Overlay Filter names the ways to pack a file.
pub(crate) const XPRESS4K: u32 = 0;
pub(crate) const LZX: u32 = 1;

/// The byte that the builder puts where a file has clusters but no content.
pub(crate) const SLACK: u8 = 0xEE;

fn align8(len: usize) -> usize {
    len.div_ceil(8) * 8
}

fn utf16(text: &str) -> Vec<u8> {
    text.encode_utf16().flat_map(u16::to_le_bytes).collect()
}

/// A resident attribute: header, name and value.
pub(crate) fn resident_attribute(ty: u32, name: &str, flags: u16, value: &[u8]) -> Vec<u8> {
    let name = utf16(name);
    let value_offset = align8(0x18 + name.len());
    let mut attribute = vec![0u8; align8(value_offset + value.len())];
    attribute[..4].copy_from_slice(&ty.to_le_bytes());
    let length = attribute.len() as u32;
    attribute[4..8].copy_from_slice(&length.to_le_bytes());
    attribute[9] = (name.len() / 2) as u8;
    attribute[0x0A..0x0C].copy_from_slice(&0x18u16.to_le_bytes());
    attribute[0x0C..0x0E].copy_from_slice(&flags.to_le_bytes());
    attribute[0x10..0x14].copy_from_slice(&(value.len() as u32).to_le_bytes());
    attribute[0x14..0x16].copy_from_slice(&(value_offset as u16).to_le_bytes());
    attribute[0x18..0x18 + name.len()].copy_from_slice(&name);
    attribute[value_offset..value_offset + value.len()].copy_from_slice(value);
    attribute
}

/// The shortest little-endian form of a signed number.
fn signed_bytes(value: i64) -> Vec<u8> {
    let bytes = value.to_le_bytes();
    let mut len = 8;
    while len > 1 {
        let (top, next) = (bytes[len - 1], bytes[len - 2]);
        let redundant = (top == 0 && next & 0x80 == 0) || (top == 0xFF && next & 0x80 != 0);
        if !redundant {
            break;
        }
        len -= 1;
    }
    bytes[..len].to_vec()
}

/// The mapping pairs of a list of runs: first cluster, or `None` for a hole,
/// and number of clusters.
fn mapping_pairs(runs: &[(Option<u64>, u64)]) -> Vec<u8> {
    let mut pairs = Vec::new();
    let mut previous = 0i64;
    for (lcn, clusters) in runs {
        let length = signed_bytes(*clusters as i64);
        let offset = match lcn {
            Some(lcn) => {
                let delta = *lcn as i64 - previous;
                previous = *lcn as i64;
                signed_bytes(delta)
            }
            None => Vec::new(),
        };
        pairs.push(((offset.len() as u8) << 4) | length.len() as u8);
        pairs.extend_from_slice(&length);
        pairs.extend_from_slice(&offset);
    }
    pairs.push(0);
    pairs
}

/// The sizes in the header of a non-resident attribute.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Sizes {
    pub(crate) allocated: u64,
    pub(crate) data: u64,
    pub(crate) initialized: u64,
}

/// A non-resident attribute: header, name and mapping pairs.
pub(crate) fn non_resident_attribute(
    ty: u32,
    name: &str,
    flags: u16,
    lowest_vcn: u64,
    runs: &[(Option<u64>, u64)],
    sizes: Sizes,
) -> Vec<u8> {
    let name = utf16(name);
    let clusters: u64 = runs.iter().map(|(_, clusters)| clusters).sum();
    let pairs = mapping_pairs(runs);
    let pairs_offset = align8(0x40 + name.len());
    let mut attribute = vec![0u8; align8(pairs_offset + pairs.len())];
    attribute[..4].copy_from_slice(&ty.to_le_bytes());
    let length = attribute.len() as u32;
    attribute[4..8].copy_from_slice(&length.to_le_bytes());
    attribute[8] = 1;
    attribute[9] = (name.len() / 2) as u8;
    attribute[0x0A..0x0C].copy_from_slice(&0x40u16.to_le_bytes());
    attribute[0x0C..0x0E].copy_from_slice(&flags.to_le_bytes());
    attribute[0x10..0x18].copy_from_slice(&lowest_vcn.to_le_bytes());
    let highest_vcn = (lowest_vcn + clusters).wrapping_sub(1);
    attribute[0x18..0x20].copy_from_slice(&highest_vcn.to_le_bytes());
    attribute[0x20..0x22].copy_from_slice(&(pairs_offset as u16).to_le_bytes());
    // Windows sets a compression unit of 16 clusters for compressed and for
    // sparse data.
    let compression_unit: u16 = if flags & (COMPRESSED | SPARSE) != 0 {
        4
    } else {
        0
    };
    attribute[0x22..0x24].copy_from_slice(&compression_unit.to_le_bytes());
    attribute[0x28..0x30].copy_from_slice(&sizes.allocated.to_le_bytes());
    attribute[0x30..0x38].copy_from_slice(&sizes.data.to_le_bytes());
    attribute[0x38..0x40].copy_from_slice(&sizes.initialized.to_le_bytes());
    attribute[0x40..0x40 + name.len()].copy_from_slice(&name);
    attribute[pairs_offset..pairs_offset + pairs.len()].copy_from_slice(&pairs);
    attribute
}

fn reference(record: u64, sequence: u16) -> u64 {
    record | u64::from(sequence) << 48
}

/// The value of a file name attribute, which is also the key of an index entry.
fn file_name_value(parent: u64, parent_sequence: u16, name: &str, directory: bool) -> Vec<u8> {
    let name = utf16(name);
    let mut value = vec![0u8; 0x42 + name.len()];
    value[..8].copy_from_slice(&reference(parent, parent_sequence).to_le_bytes());
    let attributes: u32 = if directory { 0x1000_0000 } else { 0x20 };
    value[0x38..0x3C].copy_from_slice(&attributes.to_le_bytes());
    value[0x40] = (name.len() / 2) as u8;
    // The Win32 namespace.
    value[0x41] = 1;
    value[0x42..].copy_from_slice(&name);
    value
}

/// How the content of a file is stored.
#[derive(Debug, Clone)]
pub(crate) enum Stored {
    /// In the record of the file.
    Resident,
    /// In runs of clusters: `Some(count)` allocates clusters, `None(count)`
    /// is a hole of a sparse file. Runs do not touch each other on the
    /// volume, so every run is a fragment.
    Runs(Vec<Run>),
}

/// One run of a file.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Run {
    /// This many clusters with content.
    Clusters(u64),
    /// This many clusters without storage.
    Hole(u64),
}

/// What a file of the volume looks like.
#[derive(Debug, Clone)]
pub(crate) struct FileSpec {
    pub(crate) content: Vec<u8>,
    pub(crate) stored: Stored,
    /// Flags of the data attribute.
    pub(crate) flags: u16,
    /// The initialised size, when it is not the size of the content.
    pub(crate) initialized: Option<u64>,
    /// The index of the run at which the data continues in a second record,
    /// which makes the file one with an attribute list.
    pub(crate) split_at: Option<usize>,
}

impl FileSpec {
    /// A file whose content is in its record.
    pub(crate) fn resident(content: &[u8]) -> Self {
        FileSpec {
            content: content.to_vec(),
            stored: Stored::Resident,
            flags: 0,
            initialized: None,
            split_at: None,
        }
    }

    /// A file in fragments of these numbers of clusters.
    pub(crate) fn fragments(content: &[u8], clusters: &[u64]) -> Self {
        let runs = clusters.iter().map(|count| Run::Clusters(*count)).collect();
        FileSpec {
            stored: Stored::Runs(runs),
            ..FileSpec::resident(content)
        }
    }

    /// A file in one run that is as long as the content needs.
    pub(crate) fn contiguous(content: &[u8]) -> Self {
        Self::fragments(content, &[content.len().div_ceil(CLUSTER) as u64])
    }

    /// A file in these runs.
    pub(crate) fn runs(content: &[u8], runs: &[Run]) -> Self {
        FileSpec {
            stored: Stored::Runs(runs.to_vec()),
            ..FileSpec::resident(content)
        }
    }

    pub(crate) fn flags(mut self, flags: u16) -> Self {
        self.flags = flags;
        self
    }

    pub(crate) fn initialized(mut self, size: u64) -> Self {
        self.initialized = Some(size);
        self
    }

    pub(crate) fn split_at(mut self, run: usize) -> Self {
        self.split_at = Some(run);
        self
    }
}

#[derive(Debug, Clone, Default)]
struct RecordSpec {
    sequence: u16,
    in_use: bool,
    directory: bool,
    links: u16,
    /// The record that this one extends.
    base: Option<u64>,
    file_attributes: u32,
    /// Type and bytes of every attribute but the standard information and
    /// the index.
    attributes: Vec<(u32, Vec<u8>)>,
    /// Name, record and sequence number of the entries of a directory.
    children: Vec<(String, u64, u16)>,
    /// The shape of the index of a directory: how many levels of blocks it
    /// has below the node in the record, and how many names a node with
    /// nodes below it holds. Without levels, all names are in the record.
    index_shape: (usize, usize),
    /// The first node of the index, once the volume is being built.
    index_root: Option<Vec<u8>>,
}

/// Builds the volume.
pub(crate) struct NtfsBuilder {
    image: Vec<u8>,
    records: BTreeMap<u64, RecordSpec>,
    next_record: u64,
    next_cluster: u64,
    /// One bit for every cluster: whether it is in use.
    map: Vec<u8>,
    volume_flags: u16,
    oem_name: [u8; 8],
    index_block_size: usize,
}

impl NtfsBuilder {
    /// A volume with its system files and an empty root directory.
    pub(crate) fn new() -> Self {
        let mut builder = NtfsBuilder {
            image: vec![0u8; VOLUME_CLUSTERS * CLUSTER],
            records: BTreeMap::new(),
            next_record: FIRST_FREE_RECORD,
            next_cluster: FIRST_FREE_CLUSTER,
            map: vec![0u8; VOLUME_CLUSTERS / 8],
            volume_flags: 0,
            oem_name: *b"NTFS    ",
            index_block_size: CLUSTER,
        };

        // The system files. Only those that a reader looks at have content.
        let names = [
            "$MFT", "$MFTMirr", "$LogFile", "$Volume", "$AttrDef", ".", "$Bitmap", "$Boot",
            "$BadClus", "$Secure", "$UpCase", "$Extend",
        ];
        for (number, name) in names.iter().enumerate() {
            let number = number as u64;
            let directory = number == ROOT || number == 11;
            let mut record = RecordSpec {
                // The first records have their number as sequence number.
                sequence: if number == 0 { 1 } else { number as u16 },
                in_use: true,
                directory,
                links: 1,
                ..RecordSpec::default()
            };
            record.attributes.push((
                TYPE_FILE_NAME,
                resident_attribute(
                    TYPE_FILE_NAME,
                    "",
                    0,
                    &file_name_value(ROOT, ROOT as u16, name, directory),
                ),
            ));
            builder.records.insert(number, record);
        }
        // Unused records that Windows keeps for itself.
        for number in 12..16 {
            builder.records.insert(
                number,
                RecordSpec {
                    sequence: number as u16,
                    in_use: true,
                    ..RecordSpec::default()
                },
            );
        }

        let whole = |clusters: u64| Sizes {
            allocated: clusters * CLUSTER as u64,
            data: clusters * CLUSTER as u64,
            initialized: clusters * CLUSTER as u64,
        };
        let mft_clusters = (MFT_RECORDS * RECORD / CLUSTER) as u64;
        builder.push_attribute(
            0,
            TYPE_DATA,
            non_resident_attribute(
                TYPE_DATA,
                "",
                0,
                0,
                &[(Some(MFT_CLUSTER), mft_clusters)],
                whole(mft_clusters),
            ),
        );
        builder.push_attribute(
            2,
            TYPE_DATA,
            non_resident_attribute(
                TYPE_DATA,
                "",
                0,
                0,
                &[(Some(LOG_CLUSTER), LOG_CLUSTERS)],
                whole(LOG_CLUSTERS),
            ),
        );
        builder.push_attribute(
            10,
            TYPE_DATA,
            non_resident_attribute(
                TYPE_DATA,
                "",
                0,
                0,
                &[(Some(UPCASE_CLUSTER), UPCASE_CLUSTERS)],
                whole(UPCASE_CLUSTERS),
            ),
        );

        // The map of the clusters, with those of the system files taken.
        builder.push_attribute(
            6,
            TYPE_DATA,
            non_resident_attribute(
                TYPE_DATA,
                "",
                0,
                0,
                &[(Some(MAP_CLUSTER), 1)],
                Sizes {
                    allocated: CLUSTER as u64,
                    data: (VOLUME_CLUSTERS / 8) as u64,
                    initialized: (VOLUME_CLUSTERS / 8) as u64,
                },
            ),
        );
        builder.take(0, FIRST_FREE_CLUSTER);

        // A journal that was never used.
        builder.set_journal(&vec![0xFF; LOG_CLUSTERS as usize * CLUSTER]);

        // Upper case for the letters of ASCII, and nothing else.
        let upcase: Vec<u8> = (0..=u16::MAX)
            .flat_map(|unit| {
                let upper = match u8::try_from(unit) {
                    Ok(byte) => u16::from(byte.to_ascii_uppercase()),
                    Err(_) => unit,
                };
                upper.to_le_bytes()
            })
            .collect();
        builder.write_clusters(UPCASE_CLUSTER, &upcase);

        // The root directory lists itself and one of the system files.
        for (name, number) in [(".", ROOT), ("$MFT", 0)] {
            let sequence = builder.records[&number].sequence;
            builder
                .record_mut(ROOT)
                .children
                .push((name.to_owned(), number, sequence));
        }
        builder
    }

    fn record_mut(&mut self, number: u64) -> &mut RecordSpec {
        self.records.get_mut(&number).unwrap()
    }

    /// Adds an attribute to a record as it is.
    pub(crate) fn push_attribute(&mut self, record: u64, ty: u32, attribute: Vec<u8>) {
        self.record_mut(record).attributes.push((ty, attribute));
    }

    /// Writes bytes to the volume, starting at a cluster.
    pub(crate) fn write_clusters(&mut self, cluster: u64, bytes: &[u8]) {
        let start = cluster as usize * CLUSTER;
        self.image[start..start + bytes.len()].copy_from_slice(bytes);
    }

    /// Replaces the start of the journal.
    pub(crate) fn set_journal(&mut self, bytes: &[u8]) {
        self.write_clusters(LOG_CLUSTER, bytes);
    }

    /// Sets the flags of the volume. 1 marks it as dirty.
    pub(crate) fn set_volume_flags(&mut self, flags: u16) {
        self.volume_flags = flags;
    }

    /// Sets the size of the blocks of the directory indexes. NTFS numbers
    /// blocks that are smaller than a cluster in another unit.
    pub(crate) fn set_index_block_size(&mut self, size: usize) {
        self.index_block_size = size;
    }

    /// Gives the index of a directory `levels` levels of blocks, in which a
    /// node that has nodes below it holds `fanout` names.
    pub(crate) fn spread_index(&mut self, directory: u64, levels: usize, fanout: usize) {
        self.record_mut(directory).index_shape = (levels, fanout);
    }

    /// Sets the name in the boot sector, which tells what the volume holds.
    pub(crate) fn set_oem_name(&mut self, name: &[u8; 8]) {
        self.oem_name = *name;
    }

    /// Sets the file attributes in the standard information of a record.
    pub(crate) fn set_file_attributes(&mut self, record: u64, attributes: u32) {
        self.record_mut(record).file_attributes = attributes;
    }

    /// Gives a record another sequence number than the one that the
    /// directory entries for it have, as if it was reused for another file.
    pub(crate) fn reuse_record(&mut self, record: u64) {
        self.record_mut(record).sequence += 1;
    }

    /// Marks a record as not in use, as if its file was deleted.
    pub(crate) fn free_record(&mut self, record: u64) {
        self.record_mut(record).in_use = false;
    }

    /// Marks clusters as in use in the map.
    fn take(&mut self, first: u64, clusters: u64) {
        for cluster in first..first + clusters {
            self.map[cluster as usize / 8] |= 1 << (cluster % 8);
        }
    }

    /// Marks every cluster as in use, as on a volume that is full.
    pub(crate) fn take_all_clusters(&mut self) {
        self.map.fill(0xFF);
    }

    /// Takes clusters that touch no other run, and returns the first.
    fn allocate(&mut self, clusters: u64) -> u64 {
        let first = self.next_cluster;
        self.take(first, clusters);
        // One cluster stays free, so that two runs never follow each other.
        self.next_cluster += clusters + 1;
        assert!(
            self.next_cluster as usize <= VOLUME_CLUSTERS,
            "the volume is full"
        );
        first
    }

    fn new_record(&mut self, parent: u64, name: &str, directory: bool) -> u64 {
        let number = self.next_record;
        self.next_record += 1;
        assert!((number as usize) < MFT_RECORDS, "the file table is full");
        self.records.insert(
            number,
            RecordSpec {
                sequence: 1,
                in_use: true,
                directory,
                ..RecordSpec::default()
            },
        );
        self.link(parent, name, number);
        number
    }

    /// Adds a name for a record to a directory: the first, or a hard link.
    pub(crate) fn link(&mut self, parent: u64, name: &str, record: u64) {
        let parent_sequence = self.records[&parent].sequence;
        let (sequence, directory) = {
            let target = &self.records[&record];
            (target.sequence, target.directory)
        };
        let value = file_name_value(parent, parent_sequence, name, directory);
        let target = self.record_mut(record);
        target.links += 1;
        target.attributes.push((
            TYPE_FILE_NAME,
            resident_attribute(TYPE_FILE_NAME, "", 0, &value),
        ));
        self.record_mut(parent)
            .children
            .push((name.to_owned(), record, sequence));
    }

    /// Adds a directory and returns its record number.
    pub(crate) fn dir(&mut self, parent: u64, name: &str) -> u64 {
        self.new_record(parent, name, true)
    }

    /// Adds a file and returns its record number.
    pub(crate) fn file(&mut self, parent: u64, name: &str, spec: FileSpec) -> u64 {
        let number = self.new_record(parent, name, false);
        self.add_data(number, "", spec);
        number
    }

    /// Adds a file of `size` bytes that Windows stores compressed as a whole:
    /// a reparse point of the Windows Overlay Filter, whose content has no
    /// clusters, with its packed form in a data stream of its own.
    pub(crate) fn packed_file(
        &mut self,
        parent: u64,
        name: &str,
        size: usize,
        algorithm: u32,
        packed: FileSpec,
    ) -> u64 {
        let hole = [Run::Hole(size.div_ceil(CLUSTER) as u64)];
        let content = FileSpec::runs(&vec![0u8; size], &hole).flags(SPARSE);
        let number = self.file(parent, name, content);
        self.add_data(number, "WofCompressedData", packed);
        // The tag and the length of what follows, then the version and the
        // provider of the filter, then the version and the way of packing.
        let mut point = Vec::new();
        for field in [0x8000_0017, 16, 1, 2, 1, algorithm] {
            point.extend_from_slice(&field.to_le_bytes());
        }
        let point = resident_attribute(TYPE_REPARSE_POINT, "", 0, &point);
        self.push_attribute(number, TYPE_REPARSE_POINT, point);
        self.set_file_attributes(number, FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_SPARSE);
        number
    }

    /// Adds a data stream to a file: the content when `name` is empty, or an
    /// alternate data stream.
    pub(crate) fn add_data(&mut self, number: u64, name: &str, spec: FileSpec) {
        let runs = match &spec.stored {
            Stored::Resident => {
                let attribute = resident_attribute(TYPE_DATA, name, spec.flags, &spec.content);
                self.push_attribute(number, TYPE_DATA, attribute);
                return;
            }
            Stored::Runs(runs) => runs.clone(),
        };

        // Lay the content out over the runs.
        let mut mapped = Vec::new();
        let mut vcn = 0u64;
        for run in &runs {
            match run {
                Run::Clusters(count) => {
                    let lcn = self.allocate(*count);
                    let mut bytes = vec![SLACK; *count as usize * CLUSTER];
                    let start = (vcn as usize * CLUSTER).min(spec.content.len());
                    let end = (start + bytes.len()).min(spec.content.len());
                    bytes[..end - start].copy_from_slice(&spec.content[start..end]);
                    self.write_clusters(lcn, &bytes);
                    mapped.push((Some(lcn), *count));
                    vcn += count;
                }
                Run::Hole(count) => {
                    mapped.push((None, *count));
                    vcn += count;
                }
            }
        }
        let sizes = Sizes {
            allocated: vcn * CLUSTER as u64,
            data: spec.content.len() as u64,
            initialized: spec.initialized.unwrap_or(spec.content.len() as u64),
        };

        let Some(split_at) = spec.split_at else {
            let attribute = non_resident_attribute(TYPE_DATA, name, spec.flags, 0, &mapped, sizes);
            self.push_attribute(number, TYPE_DATA, attribute);
            return;
        };

        // The first runs stay in the record of the file. The others go to a
        // record of their own, and an attribute list ties the two together.
        let (first, second) = mapped.split_at(split_at);
        let second_vcn: u64 = first.iter().map(|(_, count)| count).sum();
        let extension = self.next_record;
        self.next_record += 1;
        self.records.insert(
            extension,
            RecordSpec {
                sequence: 1,
                in_use: true,
                base: Some(number),
                ..RecordSpec::default()
            },
        );
        self.push_attribute(
            number,
            TYPE_DATA,
            non_resident_attribute(TYPE_DATA, name, spec.flags, 0, first, sizes),
        );
        // Only the first piece of an attribute carries the sizes.
        let no_sizes = Sizes {
            allocated: 0,
            data: 0,
            initialized: 0,
        };
        self.push_attribute(
            extension,
            TYPE_DATA,
            non_resident_attribute(TYPE_DATA, name, spec.flags, second_vcn, second, no_sizes),
        );
        // The list is made when the volume is built, because it names the
        // attributes by numbers that are given then.
        self.push_attribute(number, TYPE_ATTRIBUTE_LIST, Vec::new());
    }

    /// The attributes of a record in the order of their types, each with the
    /// number that it gets.
    fn numbered_attributes(&self, number: u64) -> Vec<(u32, u16, Vec<u8>)> {
        let record = &self.records[&number];
        let mut attributes: Vec<(u32, Vec<u8>)> = Vec::new();
        if record.base.is_none() {
            let mut value = vec![0u8; 0x48];
            value[0x20..0x24].copy_from_slice(&record.file_attributes.to_le_bytes());
            attributes.push((
                TYPE_STANDARD_INFORMATION,
                resident_attribute(TYPE_STANDARD_INFORMATION, "", 0, &value),
            ));
        }
        attributes.extend(record.attributes.iter().cloned());
        if number == 3 {
            let mut value = vec![0u8; 12];
            value[8] = 3;
            value[9] = 1;
            value[10..12].copy_from_slice(&self.volume_flags.to_le_bytes());
            attributes.push((
                TYPE_VOLUME_INFORMATION,
                resident_attribute(TYPE_VOLUME_INFORMATION, "", 0, &value),
            ));
        }
        if record.directory {
            let root = match &record.index_root {
                Some(root) => root.clone(),
                None => self.index_root(number).0,
            };
            attributes.push((
                TYPE_INDEX_ROOT,
                resident_attribute(TYPE_INDEX_ROOT, "$I30", 0, &root),
            ));
        }
        attributes.sort_by_key(|(ty, _)| *ty);
        attributes
            .into_iter()
            .enumerate()
            .map(|(instance, (ty, mut bytes))| {
                if !bytes.is_empty() {
                    bytes[0x0E..0x10].copy_from_slice(&(instance as u16).to_le_bytes());
                }
                (ty, instance as u16, bytes)
            })
            .collect()
    }

    /// One entry of an index node: a name, or the entry that ends the node
    /// when there is none, and the block with the names before it.
    fn index_entry(
        &self,
        directory: u64,
        child: Option<&(String, u64, u16)>,
        block: Option<u64>,
    ) -> Vec<u8> {
        let mut entry = vec![0u8; 0x10];
        let mut flags = 0u8;
        match child {
            Some((name, child, sequence)) => {
                let is_directory = self.records[child].directory;
                let parent_sequence = self.records[&directory].sequence;
                let key = file_name_value(directory, parent_sequence, name, is_directory);
                entry[..8].copy_from_slice(&reference(*child, *sequence).to_le_bytes());
                entry[10..12].copy_from_slice(&(key.len() as u16).to_le_bytes());
                entry.extend_from_slice(&key);
                entry.resize(align8(entry.len()), 0);
            }
            None => flags |= 2,
        }
        if let Some(block) = block {
            flags |= 1;
            entry.extend_from_slice(&block.to_le_bytes());
        }
        let length = entry.len() as u16;
        entry[8..10].copy_from_slice(&length.to_le_bytes());
        entry[12] = flags;
        entry
    }

    /// The entries of the index node for these names, which are in order.
    /// With `levels` above zero, the node keeps `fanout` names and the
    /// others go to blocks below it, which are added to `blocks`.
    fn index_node(
        &self,
        directory: u64,
        children: &[(String, u64, u16)],
        levels: usize,
        fanout: usize,
        blocks: &mut Vec<Vec<u8>>,
    ) -> Vec<u8> {
        let mut entries = Vec::new();
        if levels == 0 {
            for child in children {
                entries.extend(self.index_entry(directory, Some(child), None));
            }
            entries.extend(self.index_entry(directory, None, None));
            return entries;
        }

        let step = children.len().div_ceil(fanout + 1).max(1);
        let mut start = 0;
        loop {
            let end = (start + step).min(children.len());
            let below = &children[start..end];
            let block = self.index_block(directory, below, levels - 1, fanout, blocks);
            match children.get(end) {
                Some(child) => {
                    entries.extend(self.index_entry(directory, Some(child), Some(block)));
                    start = end + 1;
                }
                None => {
                    entries.extend(self.index_entry(directory, None, Some(block)));
                    return entries;
                }
            }
        }
    }

    /// Puts the index node for these names into a block of its own, and
    /// returns the number that the index knows the block by.
    fn index_block(
        &self,
        directory: u64,
        children: &[(String, u64, u16)],
        levels: usize,
        fanout: usize,
        blocks: &mut Vec<Vec<u8>>,
    ) -> u64 {
        let index = blocks.len();
        blocks.push(Vec::new());
        let entries = self.index_node(directory, children, levels, fanout, blocks);

        let size = self.index_block_size;
        // Blocks that are smaller than a cluster are numbered in units of
        // 512 bytes, others in clusters.
        let unit = if size < CLUSTER { 0x200 } else { CLUSTER };
        let number = (index * size / unit) as u64;

        let sectors = size / 0x200;
        let entries_offset = align8(0x28 + 2 * (sectors + 1));
        assert!(
            entries_offset + entries.len() <= size,
            "an index block of record {directory} is too small for its names"
        );
        let mut block = vec![0u8; size];
        block[..4].copy_from_slice(b"INDX");
        block[4..6].copy_from_slice(&0x28u16.to_le_bytes());
        block[6..8].copy_from_slice(&(sectors as u16 + 1).to_le_bytes());
        block[0x10..0x18].copy_from_slice(&number.to_le_bytes());
        let used = (entries_offset - 0x18 + entries.len()) as u32;
        block[0x18..0x1C].copy_from_slice(&(entries_offset as u32 - 0x18).to_le_bytes());
        block[0x1C..0x20].copy_from_slice(&used.to_le_bytes());
        block[0x20..0x24].copy_from_slice(&(size as u32 - 0x18).to_le_bytes());
        block[0x24] = u8::from(levels > 0);
        block[entries_offset..entries_offset + entries.len()].copy_from_slice(&entries);

        // The update sequence, with the number 0x0077.
        block[0x28..0x2A].copy_from_slice(&[0x77, 0x00]);
        for sector in 0..sectors {
            let end = (sector + 1) * 0x200;
            block.copy_within(end - 2..end, 0x2A + 2 * sector);
            block[end - 2..end].copy_from_slice(&[0x77, 0x00]);
        }
        blocks[index] = block;
        number
    }

    /// The index of a directory: the node that is in its record, and the
    /// blocks of the other nodes.
    fn index_root(&self, number: u64) -> (Vec<u8>, Vec<Vec<u8>>) {
        let record = &self.records[&number];
        let mut children = record.children.clone();
        children.sort_by_key(|(name, _, _)| {
            name.to_ascii_uppercase()
                .encode_utf16()
                .collect::<Vec<u16>>()
        });
        let (levels, fanout) = record.index_shape;
        let mut blocks = Vec::new();
        let entries = self.index_node(number, &children, levels, fanout, &mut blocks);

        let mut root = vec![0u8; 0x20];
        root[..4].copy_from_slice(&TYPE_FILE_NAME.to_le_bytes());
        // Collation by file name.
        root[4..8].copy_from_slice(&1u32.to_le_bytes());
        root[8..12].copy_from_slice(&(self.index_block_size as u32).to_le_bytes());
        root[12] = 1;
        let size = (0x10 + entries.len()) as u32;
        root[0x10..0x14].copy_from_slice(&0x10u32.to_le_bytes());
        root[0x14..0x18].copy_from_slice(&size.to_le_bytes());
        root[0x18..0x1C].copy_from_slice(&size.to_le_bytes());
        root[0x1C] = u8::from(levels > 0);
        root.extend_from_slice(&entries);
        (root, blocks)
    }

    /// Lays out the indexes of all directories: the blocks go to clusters
    /// that do not follow each other.
    fn place_indexes(&mut self) {
        let directories: Vec<u64> = self
            .records
            .iter()
            .filter(|(_, record)| record.directory)
            .map(|(number, _)| *number)
            .collect();
        for number in directories {
            let (root, blocks) = self.index_root(number);
            self.record_mut(number).index_root = Some(root);
            if blocks.is_empty() {
                continue;
            }
            let bytes = blocks.concat();
            let mut runs = Vec::new();
            for cluster in bytes.chunks(CLUSTER) {
                let lcn = self.allocate(1);
                self.write_clusters(lcn, cluster);
                runs.push((Some(lcn), 1));
            }
            let sizes = Sizes {
                allocated: (runs.len() * CLUSTER) as u64,
                data: bytes.len() as u64,
                initialized: bytes.len() as u64,
            };
            let attribute =
                non_resident_attribute(TYPE_INDEX_ALLOCATION, "$I30", 0, 0, &runs, sizes);
            self.push_attribute(number, TYPE_INDEX_ALLOCATION, attribute);
        }
    }

    /// The attribute list of a record: one entry for each of its attributes
    /// and for each attribute of the records that extend it.
    fn attribute_list(&self, number: u64) -> Vec<u8> {
        let mut entries: Vec<(u32, u64, Vec<u8>)> = Vec::new();
        let holders = self
            .records
            .iter()
            .filter(|(holder, record)| **holder == number || record.base == Some(number));
        for (holder, record) in holders {
            for (ty, instance, bytes) in self.numbered_attributes(*holder) {
                if ty == TYPE_ATTRIBUTE_LIST {
                    continue;
                }
                let name_length = bytes[9] as usize;
                let name_offset = u16::from_le_bytes([bytes[0x0A], bytes[0x0B]]) as usize;
                let name = &bytes[name_offset..name_offset + 2 * name_length];
                let lowest_vcn = if bytes[8] != 0 {
                    u64::from_le_bytes(bytes[0x10..0x18].try_into().unwrap())
                } else {
                    0
                };
                let mut entry = vec![0u8; align8(0x1A + name.len())];
                entry[..4].copy_from_slice(&ty.to_le_bytes());
                let length = entry.len() as u16;
                entry[4..6].copy_from_slice(&length.to_le_bytes());
                entry[6] = name_length as u8;
                entry[7] = 0x1A;
                entry[8..0x10].copy_from_slice(&lowest_vcn.to_le_bytes());
                entry[0x10..0x18]
                    .copy_from_slice(&reference(*holder, record.sequence).to_le_bytes());
                entry[0x18..0x1A].copy_from_slice(&instance.to_le_bytes());
                entry[0x1A..0x1A + name.len()].copy_from_slice(name);
                entries.push((ty, lowest_vcn, entry));
            }
        }
        entries.sort_by_key(|(ty, lowest_vcn, _)| (*ty, *lowest_vcn));
        entries
            .into_iter()
            .flat_map(|(_, _, entry)| entry)
            .collect()
    }

    /// The bytes of a record as they are stored.
    fn encode_record(&self, number: u64) -> Vec<u8> {
        let record = &self.records[&number];
        let mut data = vec![0u8; RECORD];
        data[..4].copy_from_slice(b"FILE");
        data[4..6].copy_from_slice(&0x30u16.to_le_bytes());
        data[6..8].copy_from_slice(&3u16.to_le_bytes());
        data[0x10..0x12].copy_from_slice(&record.sequence.to_le_bytes());
        data[0x12..0x14].copy_from_slice(&record.links.to_le_bytes());
        data[0x14..0x16].copy_from_slice(&0x38u16.to_le_bytes());
        let flags = u16::from(record.in_use) | u16::from(record.directory) << 1;
        data[0x16..0x18].copy_from_slice(&flags.to_le_bytes());
        data[0x1C..0x20].copy_from_slice(&(RECORD as u32).to_le_bytes());
        if let Some(base) = record.base {
            let base_sequence = self.records[&base].sequence;
            data[0x20..0x28].copy_from_slice(&reference(base, base_sequence).to_le_bytes());
        }
        data[0x2C..0x30].copy_from_slice(&(number as u32).to_le_bytes());

        let attributes = self.numbered_attributes(number);
        data[0x28..0x2A].copy_from_slice(&(attributes.len() as u16).to_le_bytes());
        let mut offset = 0x38;
        for (ty, instance, mut bytes) in attributes {
            if ty == TYPE_ATTRIBUTE_LIST {
                bytes = resident_attribute(ty, "", 0, &self.attribute_list(number));
                bytes[0x0E..0x10].copy_from_slice(&instance.to_le_bytes());
            }
            assert!(
                offset + bytes.len() + 8 <= RECORD,
                "record {number} is too small for its attributes"
            );
            data[offset..offset + bytes.len()].copy_from_slice(&bytes);
            offset += bytes.len();
        }
        data[offset..offset + 4].copy_from_slice(&u32::MAX.to_le_bytes());
        data[0x18..0x1C].copy_from_slice(&((offset + 8) as u32).to_le_bytes());

        // The update sequence: the number 0x0042 at the end of both blocks,
        // and the bytes that were there in the array.
        data[0x30..0x32].copy_from_slice(&[0x42, 0x00]);
        for (block, entry) in [(510, 0x32), (1022, 0x34)] {
            data.copy_within(block..block + 2, entry);
            data[block..block + 2].copy_from_slice(&[0x42, 0x00]);
        }
        data
    }

    /// The volume.
    pub(crate) fn build(mut self) -> Vec<u8> {
        self.place_indexes();
        let map = self.map.clone();
        self.write_clusters(MAP_CLUSTER, &map);
        for number in self.records.keys().copied().collect::<Vec<u64>>() {
            let record = self.encode_record(number);
            let start = MFT_CLUSTER as usize * CLUSTER + number as usize * RECORD;
            self.image[start..start + RECORD].copy_from_slice(&record);
        }

        let boot = &mut self.image[..0x200];
        boot[..3].copy_from_slice(&[0xEB, 0x52, 0x90]);
        boot[3..11].copy_from_slice(&self.oem_name);
        boot[0x0B..0x0D].copy_from_slice(&0x200u16.to_le_bytes());
        boot[0x0D] = (CLUSTER / 0x200) as u8;
        boot[0x15] = 0xF8;
        boot[0x24..0x28].copy_from_slice(&0x0080_0080u32.to_le_bytes());
        let sectors = (VOLUME_CLUSTERS * CLUSTER / 0x200) as u64;
        boot[0x28..0x30].copy_from_slice(&sectors.to_le_bytes());
        boot[0x30..0x38].copy_from_slice(&MFT_CLUSTER.to_le_bytes());
        boot[0x38..0x40].copy_from_slice(&(VOLUME_CLUSTERS as u64 / 2).to_le_bytes());
        // Records of 2^10 bytes. The size of an index block is a number of
        // clusters, or the negative of the power of two when it is smaller.
        boot[0x40] = 0xF6;
        boot[0x44] = if self.index_block_size < CLUSTER {
            (self.index_block_size.trailing_zeros() as u8).wrapping_neg()
        } else {
            (self.index_block_size / CLUSTER) as u8
        };
        boot[0x48..0x50].copy_from_slice(&0x1234_5678_9ABC_DEF0u64.to_le_bytes());
        boot[0x1FE..0x200].copy_from_slice(&[0x55, 0xAA]);
        self.image
    }

    /// Position on the volume of a record of the file table.
    pub(crate) fn record_position(number: u64) -> usize {
        MFT_CLUSTER as usize * CLUSTER + number as usize * RECORD
    }
}
