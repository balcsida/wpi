use wpi_bytes::Guid;

/// One entry of the partition table.
///
/// The sector fields keep the behaviour of the C# `Partition` class, where a
/// size can be set before the first sector is known: the size is remembered
/// and the last sector follows once the first sector is set.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Partition {
    /// Partition name, at most 36 UTF-16 code units on disk.
    pub name: String,
    /// Partition type GUID.
    pub partition_type_guid: Guid,
    /// Unique partition GUID.
    pub partition_guid: Guid,
    /// Attribute flags.
    pub attributes: u64,
    first_sector: u64,
    last_sector: u64,
    /// A size that was set while the first sector was still unknown. Zero
    /// means the size follows from the first and last sector.
    pending_size: u64,
}

impl Partition {
    /// Creates a partition with only a name. Everything else is zero.
    pub fn named(name: impl Into<String>) -> Self {
        Partition {
            name: name.into(),
            ..Partition::default()
        }
    }

    /// Creates a partition with a name and its first and last sector.
    pub fn with_sectors(name: impl Into<String>, first_sector: u64, last_sector: u64) -> Self {
        Partition {
            name: name.into(),
            first_sector,
            last_sector,
            ..Partition::default()
        }
    }

    /// First sector of the partition.
    pub fn first_sector(&self) -> u64 {
        self.first_sector
    }

    /// Sets the first sector. A size that was set earlier moves the last sector along.
    pub fn set_first_sector(&mut self, value: u64) {
        self.first_sector = value;
        if self.pending_size != 0 {
            self.last_sector = value.wrapping_add(self.pending_size).wrapping_sub(1);
        }
    }

    /// Last sector of the partition, inclusive.
    pub fn last_sector(&self) -> u64 {
        self.last_sector
    }

    /// Sets the last sector and forgets a size that was set earlier.
    pub fn set_last_sector(&mut self, value: u64) {
        self.last_sector = value;
        self.pending_size = 0;
    }

    /// Size in sectors.
    pub fn size_in_sectors(&self) -> u64 {
        if self.pending_size != 0 {
            self.pending_size
        } else {
            self.last_sector
                .wrapping_sub(self.first_sector)
                .wrapping_add(1)
        }
    }

    /// Sets the size. When the first sector is known the last sector is
    /// updated right away, otherwise the size is kept until it is.
    pub fn set_size_in_sectors(&mut self, value: u64) {
        self.pending_size = value;
        if self.first_sector != 0 {
            self.set_last_sector(self.first_sector.wrapping_add(value).wrapping_sub(1));
        }
    }

    /// The Windows volume path of the partition: `\\?\Volume{guid}\`.
    pub fn volume(&self) -> String {
        format!(r"\\?\Volume{{{}}}\", self.partition_guid)
    }
}

/// Compares partition names the way the C# code does, ignoring case.
pub(crate) fn names_equal(a: &str, b: &str) -> bool {
    a == b || a.to_lowercase() == b.to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn size_follows_first_and_last_sector() {
        let p = Partition::with_sectors("DPP", 0x1000, 0x4FFF);
        assert_eq!(p.size_in_sectors(), 0x4000);
    }

    #[test]
    fn size_set_with_known_first_sector_moves_last_sector() {
        let mut p = Partition::with_sectors("EFIESP", 0x8000, 0x8FFF);
        p.set_size_in_sectors(0x20000);
        assert_eq!(p.last_sector(), 0x27FFF);
        assert_eq!(p.size_in_sectors(), 0x20000);

        // The size is not sticky: moving the first sector keeps the last sector.
        p.set_first_sector(0x9000);
        assert_eq!(p.last_sector(), 0x27FFF);
        assert_eq!(p.size_in_sectors(), 0x1F000);
    }

    #[test]
    fn size_set_before_first_sector_is_remembered() {
        let mut p = Partition::named("Data");
        p.set_size_in_sectors(0x100);
        assert_eq!(p.last_sector(), 0);
        assert_eq!(p.size_in_sectors(), 0x100);

        p.set_first_sector(0x5000);
        assert_eq!(p.last_sector(), 0x50FF);
        assert_eq!(p.size_in_sectors(), 0x100);

        // Setting the last sector drops the remembered size.
        p.set_last_sector(0x5FFF);
        assert_eq!(p.size_in_sectors(), 0x1000);
    }

    #[test]
    fn volume_path_uses_braces() {
        let mut p = Partition::named("MainOS");
        p.partition_guid = "a76b8ce2-0187-4c13-8fca-8651c9b0620a".parse().unwrap();
        assert_eq!(
            p.volume(),
            r"\\?\Volume{a76b8ce2-0187-4c13-8fca-8651c9b0620a}\"
        );
    }

    #[test]
    fn names_compare_without_case() {
        assert!(names_equal("MainOS", "MAINOS"));
        assert!(names_equal("efiesp", "EFIESP"));
        assert!(!names_equal("SBL1", "SBL2"));
    }
}
