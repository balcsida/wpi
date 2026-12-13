//! The model of the UEFI memory pool of the flash application
//! (`UefiMemorySim`, `Allocation` and `FreeMemRange` in the C#).
//!
//! The older custom flash method lays the FFU headers of a reference image
//! out the way the boot services of the phone would place them: every pool
//! allocation is rounded up to whole pages, gets a head of 16 bytes
//! (`phd0`, size, memory type) and a tail of 8 bytes (`ptal`, size), and new
//! allocations go below the ones already made. The exploit header is then cut
//! from this picture, so that it overflows its own allocation into the
//! headers above it with exactly the bytes they must hold.
//!
//! In the C# the model is a static class. Here it is a value, so that more
//! than one can exist; [`UefiMemorySim::reset`] is the C# `Reset`.
//!
//! The C# code is ported with its quirks, which change what the older method
//! sends and must therefore stay:
//! - [`round_up_to_pages`] adds the size of head and tail but does not round.
//! - [`UefiMemorySim::allocate_pages`] leaves every field but `total_start`
//!   at 0.
//! - [`UefiMemorySim::free_pool`] indexes past its list in two cases and
//!   compares with the wrong neighbour when it merges free ranges. Where the
//!   C# throws, this returns [`Error::FreeRangeIndex`] after making the same
//!   changes the C# made before it threw.

use wpi_bytes::{le, text};

use crate::{Error, Result};

/// Size of a page of the model.
pub const PAGE_SIZE: u32 = 0x1000;

/// Size of the head of a pool allocation.
pub const POOL_HEAD_SIZE: u32 = 16;

/// Size of the tail of a pool allocation.
pub const POOL_TAIL_SIZE: u32 = 8;

/// The largest byte array .NET can make; the C# fails beyond it.
const MAX_BUFFER: u64 = 0x7FFF_FFC7;

/// `UefiMemorySim.RoundUpToPages`. It returns `size + 0x18` without rounding:
/// the rounded value is computed and thrown away in the C#.
pub fn round_up_to_pages(size: u32) -> u32 {
    size.wrapping_add(0x18)
}

/// Where an allocation lies in the buffer of the model. All ends are
/// inclusive, as in the C#.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Allocation {
    /// First byte of the allocation.
    pub total_start: u32,
    /// Last byte of the allocation.
    pub total_end: u32,
    /// First byte of the content.
    pub content_start: u32,
    /// Last byte of the content.
    pub content_end: u32,
    /// First byte of the head (`phd0`).
    pub head_start: u32,
    /// Last byte of the head.
    pub head_end: u32,
    /// First byte of the tail (`ptal`).
    pub tail_start: u32,
    /// Last byte of the tail.
    pub tail_end: u32,
}

impl Allocation {
    /// `TotalEnd - TotalStart + 1`, wrapping as the C# does.
    pub fn total_size(&self) -> u32 {
        self.total_end
            .wrapping_sub(self.total_start)
            .wrapping_add(1)
    }

    /// `ContentEnd - ContentStart + 1`, wrapping as the C# does.
    pub fn content_size(&self) -> u32 {
        self.content_end
            .wrapping_sub(self.content_start)
            .wrapping_add(1)
    }

    fn shift(&mut self, by: u32) {
        for field in [
            &mut self.total_start,
            &mut self.total_end,
            &mut self.head_start,
            &mut self.head_end,
            &mut self.content_start,
            &mut self.content_end,
            &mut self.tail_start,
            &mut self.tail_end,
        ] {
            *field = field.wrapping_add(by);
        }
    }
}

/// A range of the buffer that was freed (`FreeMemRange`). Both ends are inclusive.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FreeMemRange {
    /// First free byte.
    pub start: u32,
    /// Last free byte.
    pub end: u32,
}

impl FreeMemRange {
    /// `End - Start + 1`, wrapping as the C# does.
    pub fn size(&self) -> u32 {
        self.end.wrapping_sub(self.start).wrapping_add(1)
    }
}

/// Names an allocation of a [`UefiMemorySim`]. It stays valid after the
/// allocation is freed, as a C# reference would; a freed allocation is no
/// longer moved when the buffer grows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct AllocationId(usize);

/// The memory model (`UefiMemorySim`).
#[derive(Debug, Clone, Default)]
pub struct UefiMemorySim {
    buffer: Vec<u8>,
    /// Every allocation ever made since the last reset, by id.
    arena: Vec<Allocation>,
    /// The live allocations (`Allocations`), ordered by `total_start`.
    allocations: Vec<usize>,
    free_ranges: Vec<FreeMemRange>,
}

impl UefiMemorySim {
    /// An empty model.
    pub fn new() -> Self {
        Self::default()
    }

    /// `Reset`: forgets the buffer and every allocation. Ids of earlier
    /// allocations must not be used afterwards.
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// The buffer of the model (`UefiMemorySim.Buffer`).
    pub fn buffer(&self) -> &[u8] {
        &self.buffer
    }

    /// The buffer, to change it the way the C# writes into `UefiMemorySim.Buffer`.
    pub fn buffer_mut(&mut self) -> &mut [u8] {
        &mut self.buffer
    }

    /// An allocation by its id.
    ///
    /// # Panics
    ///
    /// When the id comes from another model or from before a reset.
    pub fn allocation(&self, id: AllocationId) -> &Allocation {
        &self.arena[id.0]
    }

    /// The live allocations, lowest address first, with their ids.
    pub fn allocations(&self) -> impl Iterator<Item = (AllocationId, &Allocation)> {
        self.allocations
            .iter()
            .map(|&index| (AllocationId(index), &self.arena[index]))
    }

    /// The free ranges, in the order the C# keeps them.
    pub fn free_ranges(&self) -> &[FreeMemRange] {
        &self.free_ranges
    }

    /// `ExtendBuffer`: puts `size` new bytes in front of the buffer and moves
    /// every live allocation and free range up by as much.
    fn extend_buffer(&mut self, size: u32) -> Result<()> {
        let new_len = self.buffer.len() as u64 + u64::from(size);
        if new_len > MAX_BUFFER {
            return Err(Error::MemoryModelTooLarge(new_len));
        }
        let mut new_buffer = vec![0u8; new_len as usize];
        new_buffer[size as usize..].copy_from_slice(&self.buffer);
        self.buffer = new_buffer;
        for &index in &self.allocations {
            self.arena[index].shift(size);
        }
        for range in &mut self.free_ranges {
            range.start = range.start.wrapping_add(size);
            range.end = range.end.wrapping_add(size);
        }
        Ok(())
    }

    /// Finds room for `total_size` bytes: the highest free range that is big
    /// enough, taken from its top, or else below the lowest allocation,
    /// growing the buffer when that is too close to its start. Returns the
    /// start of the room; the caller fills in the rest.
    fn find_room(&mut self, total_size: u32) -> Result<u32> {
        for i in (0..self.free_ranges.len()).rev() {
            if self.free_ranges[i].size() >= total_size {
                let start = self.free_ranges[i]
                    .end
                    .wrapping_sub(total_size)
                    .wrapping_add(1);
                if self.free_ranges[i].size() == total_size {
                    self.free_ranges.remove(i);
                } else {
                    self.free_ranges[i].end = self.free_ranges[i].end.wrapping_sub(total_size);
                }
                return Ok(start);
            }
        }

        let free_buffer = match self.allocations.first() {
            Some(&lowest) => self.arena[lowest].total_start,
            None => self.buffer.len() as u32,
        };
        if free_buffer < total_size {
            self.extend_buffer(total_size - free_buffer)?;
        }
        // Without allocations the C# leaves TotalStart at 0 whatever the size
        // of the buffer; the value it computes for that case is never used.
        Ok(match self.allocations.first() {
            Some(&lowest) => self.arena[lowest].total_start.wrapping_sub(total_size),
            None => 0,
        })
    }

    /// Puts a new allocation into the ordered list, before the first one
    /// that starts higher.
    fn insert(&mut self, allocation: Allocation) -> AllocationId {
        let index = self.arena.len();
        self.arena.push(allocation);
        let position = self
            .allocations
            .iter()
            .position(|&other| allocation.total_start < self.arena[other].total_start)
            .unwrap_or(self.allocations.len());
        self.allocations.insert(position, index);
        AllocationId(index)
    }

    /// `AllocatePages`. Only `total_start` of the result is set; the C#
    /// leaves the other fields at 0.
    pub fn allocate_pages(&mut self, size: u32) -> Result<AllocationId> {
        if !size.is_multiple_of(PAGE_SIZE) {
            return Err(Error::AllocationNotSupported("Wrong allocation size"));
        }
        let total_start = self.find_room(size)?;
        Ok(self.insert(Allocation {
            total_start,
            ..Allocation::default()
        }))
    }

    /// `AllocatePool`: an allocation of `size` bytes of content, with head and
    /// tail written into the buffer.
    pub fn allocate_pool(&mut self, size: u32) -> Result<AllocationId> {
        let mut total_size = size.wrapping_add(POOL_HEAD_SIZE + POOL_TAIL_SIZE);
        if total_size < PAGE_SIZE {
            return Err(Error::AllocationNotSupported(
                "Allocation of small memory area's is not supported by this UEFI memory management simulator",
            ));
        }
        if !total_size.is_multiple_of(PAGE_SIZE) {
            total_size = (total_size / PAGE_SIZE + 1).wrapping_mul(PAGE_SIZE);
        }

        let total_start = self.find_room(total_size)?;
        let head_start = total_start;
        let head_end = head_start.wrapping_add(POOL_HEAD_SIZE - 1);
        let content_start = head_end.wrapping_add(1);
        let content_end = content_start.wrapping_add(size).wrapping_sub(1);
        let tail_start = content_end.wrapping_add(1);
        let allocation = Allocation {
            total_start,
            total_end: total_start.wrapping_add(total_size).wrapping_sub(1),
            head_start,
            head_end,
            content_start,
            content_end,
            tail_start,
            tail_end: tail_start.wrapping_add(POOL_TAIL_SIZE - 1),
        };

        // The size in head and tail is the size the phone writes (content plus
        // head and tail), not the rounded size. The older method relies on
        // this when it ends with a crash: see the comments in the C#.
        let recorded = size.wrapping_add(POOL_HEAD_SIZE + POOL_TAIL_SIZE);
        let head = head_start as usize;
        let tail = tail_start as usize;
        self.write_ascii(head, "phd0")?;
        self.write_u32(head + 0x04, recorded)?;
        self.write_u32(head + 0x08, 0x04)?; // EfiBootServicesData
        self.write_u32(head + 0x0C, 0x00)?;
        self.write_ascii(tail, "ptal")?;
        self.write_u32(tail + 0x04, recorded)?;

        Ok(self.insert(allocation))
    }

    /// `FreePool`. Freeing an allocation that is not live does nothing.
    pub fn free_pool(&mut self, id: AllocationId) -> Result<()> {
        let Some(position) = self.allocations.iter().position(|&index| index == id.0) else {
            return Ok(());
        };
        self.allocations.remove(position);

        if self.allocations.is_empty() {
            self.free_ranges.clear();
            return Ok(());
        }

        let freed = self.arena[id.0];
        let new_range = FreeMemRange {
            start: freed.total_start,
            end: freed.total_end,
        };
        let mut i = match self
            .free_ranges
            .iter()
            .position(|range| new_range.start < range.start)
        {
            Some(i) => {
                self.free_ranges.insert(i, new_range);
                i
            }
            None => {
                // The C# sets the index one past the range it just added, and
                // the next statement reads there.
                self.free_ranges.push(new_range);
                self.free_ranges.len()
            }
        };

        if i > 0 {
            let current = self.free_range_at(i as i64)?;
            if current.start == self.free_ranges[i - 1].end.wrapping_add(1) {
                self.free_ranges[i - 1].end = current.end;
                self.free_ranges.remove(i);
                i -= 1;
            }
        }

        // The C# compares with the range before this one where it means the
        // one after it, and reads before the start of the list when this is
        // the first range.
        if (i as i64) < self.free_ranges.len() as i64 - 1 {
            let current = self.free_range_at(i as i64)?;
            let previous = self.free_range_at(i as i64 - 1)?;
            if current.end == previous.start.wrapping_sub(1) {
                self.free_ranges[i].end = self.free_ranges[i + 1].end;
                self.free_ranges.remove(i + 1);
            }
        }

        let lowest = self.arena[self.allocations[0]].total_start;
        if self.free_range_at(i as i64)?.start < lowest {
            self.free_ranges.remove(i);
        }
        Ok(())
    }

    fn free_range_at(&self, index: i64) -> Result<FreeMemRange> {
        usize::try_from(index)
            .ok()
            .and_then(|index| self.free_ranges.get(index).copied())
            .ok_or(Error::FreeRangeIndex {
                index,
                count: self.free_ranges.len(),
            })
    }

    /// `Allocation.CopyToThisAllocation`: copies `source` into the content of
    /// the allocation at `content_offset`. Like the C#, it does not stop at
    /// the end of the allocation, only at the end of the buffer.
    pub fn copy_to(&mut self, id: AllocationId, content_offset: u32, source: &[u8]) -> Result<()> {
        let start = u64::from(self.allocation(id).content_start) + u64::from(content_offset);
        let size = self.buffer.len();
        let end = start + source.len() as u64;
        if end > size as u64 {
            return Err(Error::range(
                "copy into an allocation",
                start,
                source.len() as u64,
                size,
            ));
        }
        self.buffer[start as usize..end as usize].copy_from_slice(source);
        Ok(())
    }

    /// `Allocation.CopyFromThisAllocation`: `len` bytes of the buffer from
    /// `content_offset` into the content of the allocation. Like the C#, it
    /// reads on past the end of the allocation, which is what the exploit
    /// header is made of.
    pub fn copy_from(&self, id: AllocationId, content_offset: u32, len: u32) -> Result<Vec<u8>> {
        let start = u64::from(self.allocation(id).content_start) + u64::from(content_offset);
        self.read(start, u64::from(len), "copy from an allocation")
    }

    pub(crate) fn read(&self, start: u64, len: u64, what: &'static str) -> Result<Vec<u8>> {
        let size = self.buffer.len();
        if start + len > size as u64 {
            return Err(Error::range(what, start, len, size));
        }
        Ok(self.buffer[start as usize..(start + len) as usize].to_vec())
    }

    pub(crate) fn read_u32(&self, offset: u64) -> Result<u32> {
        let at = usize::try_from(offset).unwrap_or(usize::MAX);
        le::read_u32(&self.buffer, at)
            .map_err(|_| Error::range("read from the memory model", offset, 4, self.buffer.len()))
    }

    pub(crate) fn write_u32(&mut self, offset: usize, value: u32) -> Result<()> {
        let size = self.buffer.len();
        le::write_u32(&mut self.buffer, offset, value)
            .map_err(|_| Error::range("write into the memory model", offset as u64, 4, size))
    }

    pub(crate) fn write_bytes(&mut self, offset: u64, data: &[u8]) -> Result<()> {
        let size = self.buffer.len();
        let end = offset + data.len() as u64;
        if end > size as u64 {
            return Err(Error::range(
                "write into the memory model",
                offset,
                data.len() as u64,
                size,
            ));
        }
        self.buffer[offset as usize..end as usize].copy_from_slice(data);
        Ok(())
    }

    fn write_ascii(&mut self, offset: usize, value: &str) -> Result<()> {
        let size = self.buffer.len();
        text::write_ascii(&mut self.buffer, offset, value, None).map_err(|_| {
            Error::range(
                "write into the memory model",
                offset as u64,
                value.len() as u64,
                size,
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_up_to_pages_only_adds_head_and_tail() {
        assert_eq!(round_up_to_pages(0), 0x18);
        assert_eq!(round_up_to_pages(0x1000), 0x1018);
        assert_eq!(round_up_to_pages(0x1234), 0x124C);
    }

    #[test]
    fn pools_stack_downwards_with_head_and_tail() {
        let mut sim = UefiMemorySim::new();
        let first = sim.allocate_pool(0x2000).unwrap();
        assert_eq!(sim.buffer().len(), 0x3000);
        let a = *sim.allocation(first);
        assert_eq!(a.total_start, 0);
        assert_eq!(a.total_end, 0x2FFF);
        assert_eq!(a.content_start, 0x10);
        assert_eq!(a.content_end, 0x200F);
        assert_eq!(a.tail_start, 0x2010);
        assert_eq!(a.tail_end, 0x2017);
        assert_eq!(&sim.buffer()[0..4], b"phd0");
        assert_eq!(le::read_u32(sim.buffer(), 4).unwrap(), 0x2018);
        assert_eq!(le::read_u32(sim.buffer(), 8).unwrap(), 4);
        assert_eq!(&sim.buffer()[0x2010..0x2014], b"ptal");

        let second = sim.allocate_pool(0x0FE8).unwrap();
        assert_eq!(sim.buffer().len(), 0x4000);
        // The first one moved up by the page that was put in front.
        assert_eq!(sim.allocation(first).total_start, 0x1000);
        assert_eq!(sim.allocation(second).total_start, 0);
        assert_eq!(sim.allocation(second).total_size(), 0x1000);
        let order: Vec<_> = sim.allocations().map(|(id, _)| id).collect();
        assert_eq!(order, vec![second, first]);
    }

    #[test]
    fn small_and_unaligned_allocations_are_refused() {
        let mut sim = UefiMemorySim::new();
        assert!(matches!(
            sim.allocate_pool(0x0FE7),
            Err(Error::AllocationNotSupported(_))
        ));
        assert!(matches!(
            sim.allocate_pages(0x1001),
            Err(Error::AllocationNotSupported(_))
        ));
    }

    #[test]
    fn pages_only_get_a_start() {
        let mut sim = UefiMemorySim::new();
        let id = sim.allocate_pages(0x2000).unwrap();
        assert_eq!(
            *sim.allocation(id),
            Allocation {
                total_start: 0,
                ..Allocation::default()
            }
        );
        assert_eq!(sim.buffer().len(), 0x2000);
    }

    #[test]
    fn freeing_the_lowest_of_three_reads_past_the_list() {
        let mut sim = UefiMemorySim::new();
        let _a = sim.allocate_pool(0x2000).unwrap();
        let _b = sim.allocate_pool(0x2000).unwrap();
        let c = sim.allocate_pool(0x2000).unwrap();
        // The new range is the only one, so it is added at the end and the
        // C# reads one past it.
        assert_eq!(
            sim.free_pool(c),
            Err(Error::FreeRangeIndex { index: 1, count: 1 })
        );
        assert_eq!(sim.allocations().count(), 2);
        assert_eq!(sim.free_ranges().len(), 1);
    }

    #[test]
    fn freeing_the_last_allocation_clears_the_ranges() {
        let mut sim = UefiMemorySim::new();
        let a = sim.allocate_pool(0x2000).unwrap();
        sim.free_pool(a).unwrap();
        assert_eq!(sim.allocations().count(), 0);
        // Freeing again does nothing.
        sim.free_pool(a).unwrap();
        // The buffer stays, and a new allocation starts at 0 again.
        let b = sim.allocate_pool(0x1000).unwrap();
        assert_eq!(sim.allocation(b).total_start, 0);
        assert_eq!(sim.buffer().len(), 0x3000);
    }

    #[test]
    fn copy_from_reads_past_the_allocation() {
        let mut sim = UefiMemorySim::new();
        let upper = sim.allocate_pool(0x1000).unwrap();
        let lower = sim.allocate_pool(0x0FE8).unwrap();
        sim.copy_to(upper, 0, &[0xAA; 4]).unwrap();
        let bytes = sim.copy_from(lower, 0, 0x2000 - 0x10).unwrap();
        // Content of the lower one starts at 0x10; the upper one starts at
        // 0x1000, its content at 0x1010.
        assert_eq!(&bytes[0x1000..0x1004], &[0xAA; 4]);
        assert!(sim.copy_from(lower, 0, 0x2FF0).is_ok());
        assert!(sim.copy_from(lower, 0, 0x2FF1).is_err());
    }
}
