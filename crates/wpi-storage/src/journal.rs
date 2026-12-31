//! The journal of an NTFS volume (`$LogFile`), as far as it tells whether
//! Windows still has changes to apply to the volume.

use crate::record::{remove_fixups, u16_at, u32_at, u64_at};

/// How much of the journal is read at once to find its two restart pages,
/// which are at most 64 KiB each.
const HEAD: u64 = 0x2_0000;

/// The pages after the two restart pages in which the journal keeps copies of
/// its last page: 2 before version 2.0, and 32 since.
const TAIL_PAGES: std::ops::Range<u64> = 2..0x22;

/// The fixed part of the record that a checkpoint ends with.
const CHECKPOINT_LEN: usize = 0x40;

/// What the journal of an NTFS volume says about how the volume was left.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JournalState {
    /// The journal was closed properly: everything in it is in the file
    /// system.
    Clean,
    /// The journal was never used: it holds only the fill bytes of a format.
    Empty,
    /// The journal is open, but the last thing in it is a checkpoint that
    /// lists no change that is still missing in the file system and no
    /// unfinished transaction. Windows has nothing to apply at the next
    /// mount.
    ///
    /// The MainOS volume in an FFU image is in this state. The NTFS drivers
    /// of Linux do not look this far: they refuse to write to such a volume,
    /// which they call unclean.
    ///
    /// What this does not rule out is a change that was logged while that
    /// last checkpoint was being written. Windows would apply it at the next
    /// mount. It can only matter to a file that Windows was changing at that
    /// moment, and to clusters that Windows was giving out or taking back
    /// then, when a file that it stores compressed is patched and moves to
    /// free clusters.
    Idle,
    /// The journal is open and holds changes that are not in the file system
    /// yet, or it cannot be told that it does not. Windows applies them at
    /// the next mount. That can move or replace a file that was being
    /// changed when the phone went down, and with it what was patched.
    ///
    /// The state is also reported when the last checkpoint is not in one
    /// page of the journal, which this crate does not follow.
    Unclean,
    /// The journal could not be read or has no valid restart page.
    Unknown,
}

/// Judges the journal of a volume.
///
/// `size` is the size of `$LogFile`, and `read` returns a part of it, or
/// `None` when that cannot be read.
pub(crate) fn journal_state(
    size: u64,
    read: &mut dyn FnMut(u64, usize) -> Option<Vec<u8>>,
) -> JournalState {
    let Some(head) = read(0, size.min(HEAD) as usize) else {
        return JournalState::Unknown;
    };
    if head.is_empty() {
        return JournalState::Unknown;
    }
    if head.iter().all(|byte| *byte == 0xFF) {
        return JournalState::Empty;
    }

    let first = restart_page(&head);
    let page_size = first.as_ref().map_or(0x1000, |page| page.system_page_size);
    let second = head.get(page_size..).and_then(restart_page);
    // Windows writes the two pages in turn. The one with the higher sequence
    // number is the current one.
    let current = match (first, second) {
        (Some(first), Some(second)) if second.current_lsn > first.current_lsn => second,
        (Some(first), _) => first,
        (None, Some(second)) => second,
        (None, None) => return JournalState::Unknown,
    };

    // The rule of the NTFS drivers of Linux: a journal that no client has
    // open, or that is marked as clean, has nothing to apply.
    if !current.in_use || current.volume_is_clean {
        return JournalState::Clean;
    }
    match ends_in_idle_checkpoint(&current, size, read) {
        Some(true) => JournalState::Idle,
        _ => JournalState::Unclean,
    }
}

/// The fields of a restart page that tell the state of the journal.
struct RestartPage {
    system_page_size: usize,
    log_page_size: usize,
    /// The number of the last record that was written when the page was.
    current_lsn: u64,
    /// Whether a client, which is NTFS itself, has the journal open.
    in_use: bool,
    volume_is_clean: bool,
    /// How many bits of a record number count the rounds of the journal.
    /// The others are the place of the record, in units of 8 bytes.
    sequence_bits: u32,
    /// Size of the header that the journal puts before a record.
    record_header_len: usize,
    /// Where the records start in a page.
    page_data_offset: usize,
    /// The number of the record that the last checkpoint of NTFS ends with,
    /// when NTFS is the one client of the journal.
    checkpoint_lsn: Option<u64>,
}

/// Reads a restart page. Returns `None` when it is not a valid one.
fn restart_page(page: &[u8]) -> Option<RestartPage> {
    const NO_CLIENT: u16 = 0xFFFF;
    const RESTART_VOLUME_IS_CLEAN: u16 = 0x0002;
    // The page has an update sequence like a file record. Everything that is
    // read here has to end before the first two bytes that it replaces.
    const LIMIT: usize = 0x1FE;

    // `CHKD` marks a page that chkdsk has changed.
    let magic = page.get(..4)?;
    if magic != b"RSTR" && magic != b"CHKD" {
        return None;
    }
    let valid_size = |size: usize| size.is_power_of_two() && (0x200..=0x1_0000).contains(&size);
    let system_page_size = u32_at(page, 0x10)? as usize;
    let log_page_size = u32_at(page, 0x14)? as usize;
    if !valid_size(system_page_size) || !valid_size(log_page_size) {
        return None;
    }
    let area = u16_at(page, 0x18)? as usize;
    if area < 0x1E || area + 0x28 > LIMIT {
        return None;
    }

    let clients = u16_at(page, area + 0x08)?;
    let client_in_use = u16_at(page, area + 0x0C)?;
    let flags = u16_at(page, area + 0x0E)?;
    // The record of the first client, which is the only one that Windows
    // ever has: the oldest record that it still needs, and its checkpoint.
    let client = area + u16_at(page, area + 0x16)? as usize;
    let checkpoint_lsn = if clients == 1 && client_in_use == 0 && client + 0x10 <= LIMIT {
        u64_at(page, client + 0x08)
    } else {
        None
    };

    Some(RestartPage {
        system_page_size,
        log_page_size,
        current_lsn: u64_at(page, area)?,
        in_use: client_in_use != NO_CLIENT,
        volume_is_clean: flags & RESTART_VOLUME_IS_CLEAN != 0,
        sequence_bits: u32_at(page, area + 0x10)?,
        record_header_len: u16_at(page, area + 0x24)? as usize,
        page_data_offset: u16_at(page, area + 0x26)? as usize,
        checkpoint_lsn,
    })
}

/// Tells whether the last record of an open journal is a checkpoint of NTFS
/// with nothing left to do. Returns `None` when that cannot be told.
fn ends_in_idle_checkpoint(
    restart: &RestartPage,
    size: u64,
    read: &mut dyn FnMut(u64, usize) -> Option<Vec<u8>>,
) -> Option<bool> {
    /// The record type of the record that ends a checkpoint.
    const CLIENT_RESTART: u32 = 2;

    let checkpoint_lsn = restart.checkpoint_lsn.filter(|lsn| *lsn != 0)?;
    // Anything that was logged after the checkpoint is a change that may not
    // be in the file system.
    if checkpoint_lsn != restart.current_lsn {
        return Some(false);
    }

    // The place of a record is in the lower bits of its number.
    let bits = restart.sequence_bits;
    if !(4..64).contains(&bits) {
        return None;
    }
    let offset = (checkpoint_lsn << bits) >> (bits - 3);
    let page_size = restart.log_page_size;
    let header_len = restart.record_header_len;
    let in_page = (offset % page_size as u64) as usize;
    let page_offset = offset - in_page as u64;
    let record_end = in_page
        .checked_add(header_len)?
        .checked_add(CHECKPOINT_LEN)?;
    if header_len < 0x30 || in_page < restart.page_data_offset || record_end > page_size {
        return None;
    }

    // The last page of the journal is not written to its place while it
    // fills up, but to the pages after the restart pages. Whichever copy
    // has the record at its place is the right one.
    let copies = TAIL_PAGES
        .map(|page| page * page_size as u64)
        .chain([page_offset]);
    for copy in copies {
        if copy
            .checked_add(page_size as u64)
            .is_none_or(|end| end > size)
        {
            continue;
        }
        let Some(mut page) = read(copy, page_size) else {
            continue;
        };
        if page.get(..4) != Some(b"RCRD") || remove_fixups(&mut page, copy).is_err() {
            continue;
        }
        let header = &page[in_page..in_page + header_len];
        let is_checkpoint = u64_at(header, 0) == Some(checkpoint_lsn)
            && u32_at(header, 0x18).is_some_and(|len| len as usize >= CHECKPOINT_LEN)
            && u32_at(header, 0x20) == Some(CLIENT_RESTART);
        if !is_checkpoint {
            continue;
        }
        // The checkpoint tells how long the tables of the pages that are
        // not written yet and of the open transactions are.
        let checkpoint = &page[in_page + header_len..record_end];
        let dirty_pages_len = u32_at(checkpoint, 0x38)?;
        let transactions_len = u32_at(checkpoint, 0x3C)?;
        return Some(dirty_pages_len == 0 && transactions_len == 0);
    }
    None
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// What a journal for the tests looks like.
    #[derive(Debug, Clone, Copy)]
    pub(crate) struct JournalSpec {
        pub(crate) current_lsn: u64,
        pub(crate) in_use: bool,
        pub(crate) clean_flag: bool,
        /// The number of the record that the checkpoint ends with.
        pub(crate) checkpoint_lsn: u64,
        /// Lengths of the tables of dirty pages and of transactions.
        pub(crate) dirty_pages_len: u32,
        pub(crate) transactions_len: u32,
        /// Which page holds the copy of the page with the checkpoint.
        pub(crate) copy_in_page: u64,
    }

    /// The number of a record at an offset of the journal, in round 0x16.
    pub(crate) fn lsn_at(offset: u64) -> u64 {
        0x16 << 20 | offset >> 3
    }

    impl JournalSpec {
        /// An open journal whose last record is a checkpoint with nothing to
        /// do, as in the MainOS of an FFU image.
        pub(crate) fn idle() -> Self {
            let lsn = lsn_at(0xCAA8);
            JournalSpec {
                current_lsn: lsn,
                in_use: true,
                clean_flag: false,
                checkpoint_lsn: lsn,
                dirty_pages_len: 0,
                transactions_len: 0,
                copy_in_page: 2,
            }
        }

        fn restart_page(&self, current_lsn: u64) -> Vec<u8> {
            let mut page = vec![0u8; 0x1000];
            page[..4].copy_from_slice(b"RSTR");
            page[4..6].copy_from_slice(&0x1Eu16.to_le_bytes());
            page[6..8].copy_from_slice(&9u16.to_le_bytes());
            page[0x10..0x14].copy_from_slice(&0x1000u32.to_le_bytes());
            page[0x14..0x18].copy_from_slice(&0x1000u32.to_le_bytes());
            page[0x18..0x1A].copy_from_slice(&0x30u16.to_le_bytes());
            page[0x1C..0x1E].copy_from_slice(&2u16.to_le_bytes());
            let area = 0x30;
            page[area..area + 8].copy_from_slice(&current_lsn.to_le_bytes());
            page[area + 0x08..area + 0x0A].copy_from_slice(&1u16.to_le_bytes());
            page[area + 0x0A..area + 0x0C].copy_from_slice(&0xFFFFu16.to_le_bytes());
            let client: u16 = if self.in_use { 0 } else { 0xFFFF };
            page[area + 0x0C..area + 0x0E].copy_from_slice(&client.to_le_bytes());
            let flags: u16 = if self.clean_flag { 2 } else { 0 };
            page[area + 0x0E..area + 0x10].copy_from_slice(&flags.to_le_bytes());
            page[area + 0x10..area + 0x14].copy_from_slice(&44u32.to_le_bytes());
            page[area + 0x14..area + 0x16].copy_from_slice(&0xE0u16.to_le_bytes());
            page[area + 0x16..area + 0x18].copy_from_slice(&0x40u16.to_le_bytes());
            page[area + 0x24..area + 0x26].copy_from_slice(&0x30u16.to_le_bytes());
            page[area + 0x26..area + 0x28].copy_from_slice(&0x40u16.to_le_bytes());
            let client = area + 0x40;
            page[client + 8..client + 0x10].copy_from_slice(&self.checkpoint_lsn.to_le_bytes());
            page
        }

        /// The page of records with the checkpoint, as it is stored.
        fn record_page(&self) -> Vec<u8> {
            let mut page = vec![0x11u8; 0x1000];
            page[..4].copy_from_slice(b"RCRD");
            page[4..6].copy_from_slice(&0x28u16.to_le_bytes());
            page[6..8].copy_from_slice(&9u16.to_le_bytes());
            let at = (self.checkpoint_lsn << 3 & 0xFFF) as usize;
            let mut record = [0u8; 0xA0];
            record[..8].copy_from_slice(&self.checkpoint_lsn.to_le_bytes());
            record[0x18..0x1C].copy_from_slice(&0x70u32.to_le_bytes());
            record[0x20..0x24].copy_from_slice(&2u32.to_le_bytes());
            let checkpoint = &mut record[0x30..];
            checkpoint[..4].copy_from_slice(&1u32.to_le_bytes());
            // An open attribute table, which says nothing about changes.
            checkpoint[0x30..0x34].copy_from_slice(&0x3D8u32.to_le_bytes());
            checkpoint[0x38..0x3C].copy_from_slice(&self.dirty_pages_len.to_le_bytes());
            checkpoint[0x3C..0x40].copy_from_slice(&self.transactions_len.to_le_bytes());
            // A record near the end of the page is cut there.
            let fits = record.len().min(0x1000 - at);
            page[at..at + fits].copy_from_slice(&record[..fits]);

            // The update sequence, with the number 0x00CD.
            page[0x28..0x2A].copy_from_slice(&[0xCD, 0x00]);
            for block in 0..8 {
                let end = (block + 1) * 0x200;
                page.copy_within(end - 2..end, 0x2A + 2 * block);
                page[end - 2..end].copy_from_slice(&[0xCD, 0x00]);
            }
            page
        }

        /// The first pages of the journal.
        pub(crate) fn build(&self) -> Vec<u8> {
            let mut journal = vec![0xFFu8; 0x2_4000];
            // The older restart page is the second.
            journal[..0x1000].copy_from_slice(&self.restart_page(self.current_lsn));
            journal[0x1000..0x2000].copy_from_slice(&self.restart_page(self.current_lsn - 0x100));
            let copy = self.copy_in_page as usize * 0x1000;
            journal[copy..copy + 0x1000].copy_from_slice(&self.record_page());
            journal
        }
    }

    fn state_of(journal: &[u8]) -> JournalState {
        journal_state(journal.len() as u64, &mut |offset, len| {
            journal
                .get(offset as usize..offset as usize + len)
                .map(<[u8]>::to_vec)
        })
    }

    #[test]
    fn the_journal_is_judged_by_its_current_restart_page() {
        let with = |current_lsn: u64, in_use: bool, clean_flag: bool| {
            let spec = JournalSpec {
                current_lsn,
                in_use,
                clean_flag,
                // No checkpoint that could be looked at.
                checkpoint_lsn: 0,
                ..JournalSpec::idle()
            };
            spec.restart_page(current_lsn)
        };
        let open = with(0x200, true, false);
        let closed = with(0x100, false, false);
        let clean = with(0x100, true, true);
        let blank = vec![0xFFu8; 0x1000];
        let zeros = vec![0u8; 0x1000];
        let journal = |first: &[u8], second: &[u8]| state_of(&[first, second].concat());

        // Both pages agree.
        assert_eq!(journal(&closed, &closed), JournalState::Clean);
        assert_eq!(journal(&clean, &clean), JournalState::Clean);
        assert_eq!(journal(&open, &open), JournalState::Unclean);

        // The page with the higher number counts, wherever it is.
        assert_eq!(journal(&open, &closed), JournalState::Unclean);
        assert_eq!(journal(&closed, &open), JournalState::Unclean);
        let newer_closed = with(0x300, false, false);
        assert_eq!(journal(&open, &newer_closed), JournalState::Clean);
        assert_eq!(journal(&newer_closed, &open), JournalState::Clean);

        // One valid page is enough.
        assert_eq!(journal(&open, &zeros), JournalState::Unclean);
        assert_eq!(journal(&zeros, &closed), JournalState::Clean);
        assert_eq!(state_of(&open), JournalState::Unclean);
        let mut chkdsk = closed.clone();
        chkdsk[..4].copy_from_slice(b"CHKD");
        assert_eq!(journal(&chkdsk, &zeros), JournalState::Clean);

        // A journal that was only formatted.
        assert_eq!(journal(&blank, &blank), JournalState::Empty);
        // Nothing that can be read.
        assert_eq!(journal(&zeros, &zeros), JournalState::Unknown);
        assert_eq!(journal(&blank, &zeros), JournalState::Unknown);
        assert_eq!(state_of(&[]), JournalState::Unknown);
        assert_eq!(state_of(b"RSTR"), JournalState::Unknown);
        assert_eq!(
            journal_state(0x2000, &mut |_, _| None),
            JournalState::Unknown
        );

        // Fields that cannot be right.
        let mut odd_page_size = open.clone();
        odd_page_size[0x10..0x14].copy_from_slice(&0x1234u32.to_le_bytes());
        assert_eq!(state_of(&odd_page_size), JournalState::Unknown);
        let mut far_area = open.clone();
        far_area[0x18..0x1A].copy_from_slice(&0x1F8u16.to_le_bytes());
        assert_eq!(state_of(&far_area), JournalState::Unknown);
        let mut near_area = open;
        near_area[0x18..0x1A].copy_from_slice(&0x10u16.to_le_bytes());
        assert_eq!(state_of(&near_area), JournalState::Unknown);
    }

    #[test]
    fn an_open_journal_that_ends_in_an_empty_checkpoint_is_idle() {
        let idle = JournalSpec::idle();
        assert_eq!(state_of(&idle.build()), JournalState::Idle);

        // The copy of the last page can be in any of the pages for it, or
        // the page can be at its own place.
        for copy_in_page in [3, 0x12, 0x21, 0xC] {
            let spec = JournalSpec {
                copy_in_page,
                ..idle
            };
            assert_eq!(
                state_of(&spec.build()),
                JournalState::Idle,
                "{copy_in_page:#x}"
            );
        }

        // Pages that are not written yet, or a transaction that is open.
        let dirty = JournalSpec {
            dirty_pages_len: 0x40,
            ..idle
        };
        assert_eq!(state_of(&dirty.build()), JournalState::Unclean);
        let transaction = JournalSpec {
            transactions_len: 0x28,
            ..idle
        };
        assert_eq!(state_of(&transaction.build()), JournalState::Unclean);

        // Something was logged after the checkpoint.
        let later = JournalSpec {
            current_lsn: idle.current_lsn + 0x20,
            ..idle
        };
        assert_eq!(state_of(&later.build()), JournalState::Unclean);

        // A journal that is closed is clean, whatever its checkpoint says.
        let closed = JournalSpec {
            in_use: false,
            ..dirty
        };
        assert_eq!(state_of(&closed.build()), JournalState::Clean);
        let flagged = JournalSpec {
            clean_flag: true,
            ..dirty
        };
        assert_eq!(state_of(&flagged.build()), JournalState::Clean);
    }

    #[test]
    fn a_checkpoint_that_cannot_be_checked_is_unclean() {
        let idle = JournalSpec::idle();
        let built = idle.build();
        let copy = 0x2000;
        let record = copy + 0xAA8;

        let with = |change: &dyn Fn(&mut Vec<u8>)| {
            let mut journal = built.clone();
            change(&mut journal);
            state_of(&journal)
        };
        // No page has the record.
        assert_eq!(
            with(&|journal| journal[copy..copy + 0x1000].fill(0xFF)),
            JournalState::Unclean
        );
        // The page is torn: one block is from an older write.
        assert_eq!(
            with(&|journal| journal[copy + 0x5FE] = 0xCC),
            JournalState::Unclean
        );
        // Another record is at the place, or one of another kind.
        assert_eq!(with(&|journal| journal[record] ^= 1), JournalState::Unclean);
        assert_eq!(
            with(&|journal| journal[record + 0x20] = 1),
            JournalState::Unclean
        );
        // A record that is too short for a checkpoint.
        assert_eq!(
            with(&|journal| journal[record + 0x18] = 0x38),
            JournalState::Unclean
        );
        // A journal that ends before the pages with the copies.
        assert_eq!(state_of(&built[..0x2000]), JournalState::Unclean);

        // Both restart pages: more clients than NTFS, a record size that
        // cannot be, and a number of sequence bits that cannot be.
        let both = |change: &dyn Fn(&mut [u8])| {
            with(&|journal| {
                let (first, rest) = journal.split_at_mut(0x1000);
                change(first);
                change(&mut rest[..0x1000]);
            })
        };
        assert_eq!(both(&|page| page[0x38] = 2), JournalState::Unclean);
        assert_eq!(both(&|page| page[0x54] = 0x20), JournalState::Unclean);
        assert_eq!(both(&|page| page[0x40] = 2), JournalState::Unclean);
        assert_eq!(both(&|page| page[0x40] = 64), JournalState::Unclean);
        // Without a checkpoint.
        assert_eq!(
            both(&|page| page[0x78..0x80].fill(0)),
            JournalState::Unclean
        );

        // A checkpoint that crosses the end of its page is not followed.
        let lsn = lsn_at(0xCFA0);
        let crossing = JournalSpec {
            current_lsn: lsn,
            checkpoint_lsn: lsn,
            ..idle
        };
        assert_eq!(state_of(&crossing.build()), JournalState::Unclean);
        // The same record a little earlier fits, and is read.
        let lsn = lsn_at(0xCF90);
        let fitting = JournalSpec {
            current_lsn: lsn,
            checkpoint_lsn: lsn,
            ..idle
        };
        assert_eq!(state_of(&fitting.build()), JournalState::Idle);
    }
}
