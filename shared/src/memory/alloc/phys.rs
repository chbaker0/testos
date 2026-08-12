use crate::memory::addr::*;
use crate::memory::page::*;

/// `FrameAllocator` clients may attempt to reserve a specific frame of memory.
/// This can fail for one of the reasons listed below.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum FrameReserveError {
    /// The requested frame was either returned by an `allocate` call or
    /// previously reserved
    FrameInUse,
}

/// A physical frame allocator
///
/// # Safety
///
/// This trait is marked `unsafe` since pretty much the entire kernel relies on
/// its correctness for safety. Implementations must uphold the following
/// invariants:
///
///   - allocations return valid memory
///   - allocations do not return allocated or reserved frames
///   - `reserve` will not succeed on an allocated or reserved frame
pub unsafe trait FrameAllocator {
    /// Allocate one frame of physical address space, if available.
    fn allocate(&mut self) -> Option<Frame> {
        self.allocate_range(0).map(|r| r.first())
    }

    /// Allocate 2^order frames aligned to 2^order, if available.
    fn allocate_range(&mut self, order: usize) -> Option<FrameRange>;

    /// Return one allocated frame of physical address space.
    ///
    /// # Safety
    ///
    /// `frame` must have been returned by allocate and not deallocated since.
    unsafe fn deallocate(&mut self, frame: Frame) {
        // SAFETY: forwarded from this fn's contract — `frame` was returned by
        // `allocate` and not deallocated since, so the one-frame range built
        // from it satisfies `deallocate_range`'s contract.
        unsafe { self.deallocate_range(FrameRange::one(frame)) }
    }

    /// Return several allocated frames of physical address space.
    ///
    /// # Safety
    ///
    /// `range` must have been returned by allocate_range and not deallocated
    /// since.
    unsafe fn deallocate_range(&mut self, range: FrameRange);

    /// Reserve a specific frame, if possible.
    fn reserve(&mut self, frame: Frame) -> Result<(), FrameReserveError>;

    /// Return a frame reserved by `reserve`.
    ///
    /// # Safety
    ///
    /// The frame must have been successfully reserved by `reserve` and not
    /// returned by `unreserve` since.
    unsafe fn unreserve(&mut self, frame: Frame);
}

/// Allocates successive frames from a given set. This can be "unwrapped" to get
/// back the unallocated frames.
///
/// Useful for allocating initial memory before using a better allocator, or
/// various other allocation patterns. Importantly, it's not possible to return
/// frames allocated by this. It's best for allocations that will last until
/// shutdown.
///
/// It does not implement `FrameAllocator` because of these restrictions.
#[derive(Debug)]
pub struct BumpFrameAllocator {
    remain: Option<FrameRange>,
}

impl BumpFrameAllocator {
    pub fn new(frames: FrameRange) -> Self {
        BumpFrameAllocator {
            remain: Some(frames),
        }
    }

    pub fn allocate(&mut self) -> Option<Frame> {
        let remain = self.remain?;
        let frame = remain.first();
        self.remain = FrameRange::new(frame.next(1)?, remain.count() - 1);
        Some(frame)
    }

    /// Get the remaining frames.
    pub fn unwrap(self) -> Option<FrameRange> {
        self.remain
    }
}

/// A very rudimentary allocator. Simply stores 1 bit per frame representing
/// whether it's available. Allocations search this bitmap for a free frame.
#[derive(Debug)]
pub struct BitmapFrameAllocator<'a> {
    bitmap: &'a mut [u8],
}

impl<'a> BitmapFrameAllocator<'a> {
    /// Creates an allocator that allocates from `bitmap`. The first bit of
    /// `bitmap` represents the frame starting at address 0. Each subsequent bit
    /// represents the next frame. 1 means it's free, and 0 means it's used.
    ///
    /// # Safety
    ///
    /// `bitmap` must accurately reflect the state of memory at construction.
    /// All frames that must be preserved or which refer to invalid memory must
    /// be marked used. All frames marked free must be available for use and not used
    /// by other code.
    pub unsafe fn new(bitmap: &'a mut [u8]) -> BitmapFrameAllocator<'a> {
        BitmapFrameAllocator { bitmap }
    }

    /// Add a new frame that wasn't present in the initial bitmap. Intended for
    /// yielding frames used during bootstrapping so they can be used later.
    ///
    /// # Safety
    ///
    /// `frame` must obviously be a valid frame of physical memory. In addition,
    /// it must not have been known by the allocator when constructed.
    pub unsafe fn add_new_frame(&mut self, frame: Frame) {
        self.unreserve_impl(frame)
    }

    // Finds the first byte of `bitmap` after `offset` with an available slot.
    #[allow(dead_code)]
    fn search_from_offset(&self, offset: usize) -> Option<usize> {
        (offset..self.bitmap.len()).find(|&i| self.bitmap[i] > 0)
    }

    fn offsets_to_frame(byte_offset: usize, bit_offset: u32) -> Frame {
        Frame::new(PhysAddress::from_raw(
            (byte_offset as u64) * PAGE_SIZE.as_raw() * 8
                + (bit_offset as u64) * PAGE_SIZE.as_raw(),
        ))
    }

    fn frame_to_offsets(frame: Frame) -> (usize, u32) {
        let addr_raw = frame.start().as_raw();
        (
            (addr_raw / PAGE_SIZE.as_raw() / 8) as usize,
            ((addr_raw / PAGE_SIZE.as_raw()) % 8) as u32,
        )
    }

    fn deallocate_impl(&mut self, frame: Frame) {
        let (byte_offset, bit_offset) = Self::frame_to_offsets(frame);
        let mask = 1 << bit_offset;
        assert_eq!(self.bitmap[byte_offset] & mask, 0);
        self.bitmap[byte_offset] |= mask;
    }

    fn unreserve_impl(&mut self, frame: Frame) {
        let (byte_offset, bit_offset) = Self::frame_to_offsets(frame);
        let mask = 1 << bit_offset;
        assert_eq!(self.bitmap[byte_offset] & mask, 0);
        self.bitmap[byte_offset] |= mask;
    }
}

// SAFETY: `allocate_range` only ever clears bits it finds set (never hands
// out a frame whose bit was already 0, i.e. already allocated/reserved), and
// `reserve` fails (rather than clearing) when the target bit is already 0.
// Both `deallocate`/`unreserve` (via `deallocate_impl`/`unreserve_impl`)
// assert the bit is currently 0 before setting it, so double-free/double-
// unreserve panics rather than silently marking an in-use frame free twice.
// Together these satisfy `FrameAllocator`'s documented invariants.
unsafe impl FrameAllocator for BitmapFrameAllocator<'_> {
    fn allocate_range(&mut self, order: usize) -> Option<FrameRange> {
        // An order of 24 gives a size of 8 MiB. Let this be the max size.
        assert!(order <= 24);
        let size = 1 << order;

        // Must find `size` contiguous free frames, aligned to `size`. For
        // `size` = 1, this corresponds to finding any 1 bit in the bitmap. For
        // `size` <= 8, a correctly aligned range will be contained within one
        // bitmap byte. If `size` >= 8, a range will be several bytes of
        // `u8::MAX`.
        //
        // Handle `size` < 8 first. We can handle `size` >= 8 on the byte level
        // instead.

        if size < 8 {
            for i in 0..self.bitmap.len() {
                let byte = &mut self.bitmap[i];
                if *byte == 0 {
                    continue;
                }

                if let Some(boff) = find_bit_group(*byte, size) {
                    let mask: u8 = ((1 << size) - 1).try_into().unwrap();
                    *byte &= !(mask << boff);
                    return FrameRange::new(Self::offsets_to_frame(i, boff.into()), size as u64);
                }
            }

            return None;
        }

        assert!(size >= 8);
        let byte_len = size / 8;

        // For sizes >= 8, an allocation will correspond to a power-of-two
        // length of bytes in the bitmap, aligned appropriately.

        'outer: for i in (0..self.bitmap.len()).step_by(byte_len) {
            if i + byte_len > self.bitmap.len() {
                return None;
            }

            for j in i..i + byte_len {
                if self.bitmap[j] != u8::MAX {
                    // Not every frame is available in this range. Try the next
                    // one.
                    continue 'outer;
                }
            }

            // Every frame in this range is available. Allocate it.
            for j in i..i + byte_len {
                self.bitmap[j] = 0;
            }

            return FrameRange::new(Self::offsets_to_frame(i, 0), size as u64);
        }

        unreachable!();
    }

    unsafe fn deallocate(&mut self, frame: Frame) {
        self.deallocate_impl(frame)
    }

    unsafe fn deallocate_range(&mut self, range: FrameRange) {
        for frame in range.iter() {
            // SAFETY: forwarded from this fn's contract — every frame in
            // `range` was returned by `allocate_range` and not deallocated
            // since, so each one satisfies `deallocate`'s contract.
            unsafe { self.deallocate(frame) };
        }
    }

    fn reserve(&mut self, frame: Frame) -> Result<(), FrameReserveError> {
        let (byte_offset, bit_offset) = Self::frame_to_offsets(frame);
        let mask = 1 << bit_offset;

        let len = self.bitmap.len();
        let bitmap_byte = self
            .bitmap
            .get_mut(byte_offset)
            .unwrap_or_else(|| panic!("frame {frame:?} exceeded bitmap size {len}"));
        let frame_is_available = *bitmap_byte & mask > 0;
        if !frame_is_available {
            return Err(FrameReserveError::FrameInUse);
        }

        *bitmap_byte &= !mask;
        Ok(())
    }

    unsafe fn unreserve(&mut self, frame: Frame) {
        self.unreserve_impl(frame)
    }
}

/// Initializes `bitmap` from `memory_map` in the format that
/// [`BitmapFrameAllocator`](self::BitmapFrameAllocator) expects. `bitmap` must
/// be large enough. Specifically, if the highest `Available` entry in
/// `memory_map` ends just before address x, `bitmap` must have length at least
/// x / 32768 (the frame size, 4096, times the number of bits in a u8, 8). Only
/// `Available` frames are recorded, so non-RAM regions above the last usable
/// RAM (e.g. high MMIO/reserved holes) need not be covered.
pub fn fill_bitmap_from_map(bitmap: &mut [u8], memory_map: &crate::memory::Map) {
    use crate::memory::MemoryType;

    // The number of memory frames per byte of `bitmap`
    const FRAMES_PER_ENTRY: u64 = 8;
    // The number of memory bytes per byte of `bitmap`.
    const BYTES_PER_ENTRY: u64 = PAGE_SIZE.as_raw() * FRAMES_PER_ENTRY;

    // Only `Available` frames are recorded below, so the bitmap only needs to
    // reach the highest usable-RAM address — not the end of the last map entry,
    // which on real UEFI maps is a high MMIO/reserved hole near the top of the
    // address space.
    let highest_available_end = memory_map
        .iter_type(MemoryType::Available)
        .map(|e| e.extent.end_address().as_raw())
        .max()
        .unwrap_or(0);
    assert!(bitmap.len() as u64 >= ceil_divide(highest_available_end, BYTES_PER_ENTRY));

    for x in bitmap.iter_mut() {
        *x = 0;
    }

    for avail_frames in crate::memory::iter_map_frames(memory_map.iter_type(MemoryType::Available))
    {
        // Frame indices are inclusive-first, exclusive-end; work in terms of
        // the inclusive last frame so the "which byte does this end in"
        // arithmetic can't underflow.
        let first = avail_frames.first().index();
        let last = avail_frames.last().index();

        let first_byte = (first / FRAMES_PER_ENTRY) as usize;
        let last_byte = (last / FRAMES_PER_ENTRY) as usize;
        let first_bit = (first % FRAMES_PER_ENTRY) as u8;
        let last_bit = (last % FRAMES_PER_ENTRY) as u8;

        // Ensure `bitmap` is large enough for every byte we're about to touch.
        assert!(last_byte < bitmap.len());

        if first_byte == last_byte {
            // The whole range lives inside one byte, so it has neither a full
            // middle nor two distinct partial ends. Handling it with the
            // leading/trailing logic below would set every bit from `first_bit`
            // up to the top of the byte, marking frames free that aren't in
            // this range at all.
            bitmap[first_byte] |= set_bits_inclusive(first_bit, last_bit);
        } else {
            // Leading partial byte, then whole bytes, then trailing partial.
            bitmap[first_byte] |= set_most_significant_bits(FRAMES_PER_ENTRY as u8 - first_bit);
            for byte in bitmap.iter_mut().take(last_byte).skip(first_byte + 1) {
                *byte = u8::MAX;
            }
            bitmap[last_byte] |= set_least_significant_bits(last_bit + 1);
        }
    }
}

/// A byte with bits `lo..=hi` (counting from the least significant) set.
///
/// # Panics
///
/// Panics if `hi >= 8` or `lo > hi`.
fn set_bits_inclusive(lo: u8, hi: u8) -> u8 {
    assert!(hi < 8);
    assert!(lo <= hi);
    set_least_significant_bits(hi + 1) & !set_least_significant_bits(lo)
}

/// Finds `len` set bits in `byte`, aligned to `len`. Returns the bit offset
/// from the least significant bit.
///
/// Example: `len` is 2, will match the following bytes (where x any bit):
/// - 0bxxxxxx11 -> Some(0)
/// - 0bxxxx1100 -> Some(2)
/// - 0bxx110000 -> Some(4)
/// - 0b11000000 -> Some(6)
///
/// # Panics
///
/// Panics if `len` >= 8 or if `len` is not a power of two.
fn find_bit_group(byte: u8, len: usize) -> Option<u8> {
    assert!(len < 8);
    assert!(len.is_power_of_two());

    // `len` set bits, not `len * 2 - 1`. The latter is accidentally correct
    // for `len` 1 and 2 but tests only 3 of the 4 bits when `len` is 4, which
    // let `allocate_range(2)` hand out a group containing a used frame.
    let mask = ((1u16 << len) - 1) as u8;
    let mut shift = 0;

    while shift < 8 {
        if (byte & (mask << shift)) >> shift == mask {
            return Some(shift);
        }
        shift += len as u8;
    }

    None
}

fn set_most_significant_bits(num_bits: u8) -> u8 {
    if num_bits == 0 {
        0
    } else if num_bits < 8 {
        u8::MAX << (8 - num_bits)
    } else {
        u8::MAX
    }
}

fn set_least_significant_bits(num_bits: u8) -> u8 {
    if num_bits == 0 {
        0
    } else if num_bits < 8 {
        u8::MAX >> (8 - num_bits)
    } else {
        u8::MAX
    }
}

fn ceil_divide(x: u64, divisor: u64) -> u64 {
    x.div_ceil(divisor)
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::memory;

    use std::vec::Vec;

    #[test]
    fn most_significant_bits() {
        assert_eq!(set_most_significant_bits(0), 0b00000000);
        assert_eq!(set_most_significant_bits(1), 0b10000000);
        assert_eq!(set_most_significant_bits(2), 0b11000000);
        assert_eq!(set_most_significant_bits(3), 0b11100000);
        assert_eq!(set_most_significant_bits(4), 0b11110000);
        assert_eq!(set_most_significant_bits(5), 0b11111000);
        assert_eq!(set_most_significant_bits(6), 0b11111100);
        assert_eq!(set_most_significant_bits(7), 0b11111110);
        assert_eq!(set_most_significant_bits(8), 0b11111111);
    }

    #[test]
    fn least_significant_bits() {
        assert_eq!(set_least_significant_bits(0), 0b00000000);
        assert_eq!(set_least_significant_bits(1), 0b00000001);
        assert_eq!(set_least_significant_bits(2), 0b00000011);
        assert_eq!(set_least_significant_bits(3), 0b00000111);
        assert_eq!(set_least_significant_bits(4), 0b00001111);
        assert_eq!(set_least_significant_bits(5), 0b00011111);
        assert_eq!(set_least_significant_bits(6), 0b00111111);
        assert_eq!(set_least_significant_bits(7), 0b01111111);
        assert_eq!(set_least_significant_bits(8), 0b11111111);
    }

    #[test]
    fn find_bit_groups() {
        assert_eq!(find_bit_group(0b00000001, 1), Some(0));
        assert_eq!(find_bit_group(0b00000011, 2), Some(0));
        assert_eq!(find_bit_group(0b00001111, 4), Some(0));

        assert_eq!(find_bit_group(0b10000000, 1), Some(7));
        assert_eq!(find_bit_group(0b11000000, 2), Some(6));
        assert_eq!(find_bit_group(0b11110000, 4), Some(4));

        assert_eq!(find_bit_group(0b00110000, 2), Some(4));
        assert_eq!(find_bit_group(0b00001100, 2), Some(2));

        assert_eq!(find_bit_group(0b11111111, 2), Some(0));
        assert_eq!(find_bit_group(0b11111100, 2), Some(2));
        assert_eq!(find_bit_group(0b11110000, 2), Some(4));

        assert_eq!(find_bit_group(0b01010101, 2), None);
        assert_eq!(find_bit_group(0b11101110, 4), None);
    }

    /// Regression: `find_bit_group` must only report a group whose bits are
    /// *all* set. The mask was built as `(len << 1) - 1` rather than
    /// `(1 << len) - 1`, which is only accidentally correct for `len` 1 and 2;
    /// for `len == 4` it tested 3 bits instead of 4 and so reported groups
    /// with a used frame in them.
    #[test]
    fn find_bit_group_only_reports_fully_free_groups() {
        for byte in 0u8..=u8::MAX {
            for len in [1usize, 2, 4] {
                let Some(off) = find_bit_group(byte, len) else {
                    continue;
                };
                let group: u8 = (((1u16 << len) - 1) as u8) << off;
                assert_eq!(
                    byte & group,
                    group,
                    "find_bit_group({byte:#010b}, {len}) returned {off}, \
                     but bits {group:#010b} are not all free"
                );
            }
        }
    }

    /// Regression: an `order == 2` (4-frame) allocation must never hand back a
    /// frame that is already allocated. `0b01110000` has frames 4,5,6 free and
    /// frame 7 in use, so no aligned 4-frame group exists in it.
    #[test]
    fn bitmap_allocator_order_2_does_not_hand_out_used_frame() {
        let mut bitmap = [0b01110000u8];
        // SAFETY: `bitmap` is a local test array, not backing any real
        // memory; there's nothing else for its "free" bits to conflict with.
        let mut allocator = unsafe { BitmapFrameAllocator::new(&mut bitmap) };

        assert_eq!(
            allocator.allocate_range(2),
            None,
            "no aligned 4-frame group is free, but the allocator returned one"
        );
    }

    /// Regression: an `Available` region that lies entirely inside one bitmap
    /// byte without crossing an 8-frame boundary must mark exactly its own
    /// frames free. Frames 9 and 10 only (byte 1, bits 1 and 2).
    #[test]
    fn fill_bitmap_range_inside_single_byte() {
        assert_eq!(
            fill_bitmap_sized(
                &map_from_pairs(
                    [(PAGE_SIZE.as_raw() * 9, PAGE_SIZE.as_raw() * 11)]
                        .iter()
                        .copied()
                ),
                2
            ),
            &[0b00000000, 0b00000110]
        );
    }

    /// As above, but in byte 0, where the trailing-partial-byte arithmetic
    /// additionally underflows (`end_aligned` is 0, and the code computes
    /// `end_aligned - 1`).
    #[test]
    fn fill_bitmap_range_inside_first_byte() {
        assert_eq!(
            fill_bitmap_sized(
                &map_from_pairs(
                    [(PAGE_SIZE.as_raw(), PAGE_SIZE.as_raw() * 3)].iter().copied()
                ),
                1
            ),
            &[0b00000110]
        );
    }

    #[test]
    fn fill_bitmap_single_element() {
        assert_eq!(
            fill_bitmap(&map_from_pairs(
                [(0, PAGE_SIZE.as_raw() * 8)].iter().copied()
            )),
            &[0b11111111]
        );
        assert_eq!(
            fill_bitmap(&map_from_pairs(
                [(0, PAGE_SIZE.as_raw() * 16)].iter().copied()
            )),
            &[0b11111111, 0b11111111]
        );
        assert_eq!(
            fill_bitmap(&map_from_pairs(
                [(0, PAGE_SIZE.as_raw() * 24)].iter().copied()
            )),
            &[0b11111111, 0b11111111, 0b11111111]
        );

        assert_eq!(
            fill_bitmap(&map_from_pairs(
                [(PAGE_SIZE.as_raw(), PAGE_SIZE.as_raw() * 24)]
                    .iter()
                    .copied()
            )),
            &[0b11111110, 0b11111111, 0b11111111]
        );
        assert_eq!(
            fill_bitmap(&map_from_pairs(
                [(0, PAGE_SIZE.as_raw() * 23)].iter().copied()
            )),
            &[0b11111111, 0b11111111, 0b01111111]
        );
        assert_eq!(
            fill_bitmap(&map_from_pairs(
                [(PAGE_SIZE.as_raw(), PAGE_SIZE.as_raw() * 23)]
                    .iter()
                    .copied()
            )),
            &[0b11111110, 0b11111111, 0b01111111]
        );

        assert_eq!(
            fill_bitmap(&map_from_pairs(
                [(PAGE_SIZE.as_raw() * 7, PAGE_SIZE.as_raw() * 17)]
                    .iter()
                    .copied()
            )),
            &[0b10000000, 0b11111111, 0b00000001]
        );
    }

    #[test]
    fn fill_bitmap_multiple_elements() {
        assert_eq!(
            fill_bitmap(&map_from_pairs(
                [
                    (0, PAGE_SIZE.as_raw() * 8),
                    (PAGE_SIZE.as_raw() * 16, PAGE_SIZE.as_raw() * 24)
                ]
                .iter()
                .copied()
            )),
            &[0b11111111, 0b00000000, 0b11111111]
        );

        assert_eq!(
            fill_bitmap(&map_from_pairs(
                [
                    (0, PAGE_SIZE.as_raw() * 9),
                    (PAGE_SIZE.as_raw() * 15, PAGE_SIZE.as_raw() * 24)
                ]
                .iter()
                .copied()
            )),
            &[0b11111111, 0b10000001, 0b11111111]
        );
    }

    #[test]
    fn fill_bitmap_off_page_boundary() {
        assert_eq!(
            fill_bitmap(&map_from_pairs(
                [(0, PAGE_SIZE.as_raw() * 8 + 1),].iter().copied()
            )),
            &[0b11111111, 0b00000000]
        );

        assert_eq!(
            fill_bitmap(&map_from_pairs(
                [
                    (0, PAGE_SIZE.as_raw() * 8 + 1),
                    (PAGE_SIZE.as_raw() * 16 - 1, PAGE_SIZE.as_raw() * 24),
                ]
                .iter()
                .copied()
            )),
            &[0b11111111, 0b00000000, 0b11111111]
        );
    }

    #[test]
    fn fill_bitmap_filters_unavailable() {
        assert_eq!(
            fill_bitmap(&memory::Map::from_entries(
                [
                    memory::MapEntry {
                        extent: memory::PhysExtent::from_raw_range_exclusive(
                            0,
                            PAGE_SIZE.as_raw() * 8
                        ),
                        mem_type: memory::MemoryType::Acpi
                    },
                    memory::MapEntry {
                        extent: memory::PhysExtent::from_raw_range_exclusive(
                            PAGE_SIZE.as_raw() * 8,
                            PAGE_SIZE.as_raw() * 16
                        ),
                        mem_type: memory::MemoryType::Available
                    }
                ]
                .iter()
                .copied()
            )),
            &[0b00000000, 0b11111111]
        );
    }

    fn map_from_pairs<T: IntoIterator<Item = (u64, u64)>>(pairs: T) -> memory::Map {
        map_from_extents(
            pairs
                .into_iter()
                .map(|(begin, end)| memory::PhysExtent::from_raw_range_exclusive(begin, end)),
        )
    }

    fn map_from_extents<T: IntoIterator<Item = memory::PhysExtent>>(extents: T) -> memory::Map {
        memory::Map::from_entries(extents.into_iter().map(|extent| memory::MapEntry {
            extent,
            mem_type: memory::MemoryType::Available,
        }))
    }

    /// Like `fill_bitmap`, but with an explicitly-sized bitmap rather than one
    /// derived from the map's last entry.
    fn fill_bitmap_sized(memory_map: &memory::Map, len: usize) -> Vec<u8> {
        let mut bitmap = Vec::new();
        bitmap.resize(len, 0);
        fill_bitmap_from_map(&mut bitmap, memory_map);
        bitmap
    }

    fn fill_bitmap(memory_map: &memory::Map) -> Vec<u8> {
        let total_memory = memory_map
            .entries()
            .last()
            .unwrap()
            .extent
            .end_address()
            .as_raw();

        let mut bitmap = Vec::new();
        bitmap.resize(
            ceil_divide(total_memory, PAGE_SIZE.as_raw() * 8) as usize,
            0,
        );

        fill_bitmap_from_map(&mut bitmap, memory_map);
        return bitmap;
    }

    #[test]
    fn bitmap_allocator_returns_correct_available_frames() {
        // In each byte, the LSB represents the first frame in the range of 8
        // frames, and the MSB represents the last.
        let mut bitmap = [0b00100000, 0b00010000, 0b00000010];
        // SAFETY: `bitmap` is a local test array, not backing any real
        // memory; there's nothing else for its "free" bits to conflict with.
        let mut allocator = unsafe { BitmapFrameAllocator::new(&mut bitmap) };
        let mut allocated_frames = std::collections::BTreeSet::new();

        assert!(allocated_frames.insert(allocator.allocate().unwrap()));
        assert!(allocated_frames.insert(allocator.allocate().unwrap()));
        assert!(allocated_frames.insert(allocator.allocate().unwrap()));

        assert_eq!(
            allocated_frames,
            vec![
                Frame::new(PhysAddress::from_zero(PAGE_SIZE * 5u64)),
                Frame::new(PhysAddress::from_zero(PAGE_SIZE * 12u64)),
                Frame::new(PhysAddress::from_zero(PAGE_SIZE * 17u64))
            ]
            .into_iter()
            .collect()
        );
    }

    #[test]
    fn bitmap_allocator_does_not_return_reserved_frame() {
        let mut bitmap = [0b01000010];
        // SAFETY: `bitmap` is a local test array, not backing any real
        // memory; there's nothing else for its "free" bits to conflict with.
        let mut allocator = unsafe { BitmapFrameAllocator::new(&mut bitmap) };

        allocator
            .reserve(Frame::new(PhysAddress::from_zero(PAGE_SIZE * 1u64)))
            .unwrap();
        assert_eq!(
            allocator.allocate().unwrap(),
            Frame::new(PhysAddress::from_zero(PAGE_SIZE * 6u64))
        );
        assert_eq!(allocator.allocate(), None);

        // SAFETY: this frame was reserved by the `reserve` call above and has
        // not been unreserved since.
        unsafe { allocator.unreserve(Frame::new(PhysAddress::from_zero(PAGE_SIZE * 1u64))) };
        assert_eq!(
            allocator.allocate().unwrap(),
            Frame::new(PhysAddress::from_zero(PAGE_SIZE * 1u64))
        );
        assert_eq!(allocator.allocate(), None);
    }

    #[test]
    fn bitmap_allocator_returns_freed_frame() {
        let mut bitmap = [0b01000010];
        // SAFETY: `bitmap` is a local test array, not backing any real
        // memory; there's nothing else for its "free" bits to conflict with.
        let mut allocator = unsafe { BitmapFrameAllocator::new(&mut bitmap) };

        let frame1 = allocator.allocate().unwrap();
        let frame2 = allocator.allocate().unwrap();
        assert_eq!(allocator.allocate(), None);

        // SAFETY: `frame2` was just returned by `allocate` and not yet
        // deallocated.
        unsafe { allocator.deallocate(frame2) };
        assert_eq!(allocator.allocate().unwrap(), frame2);

        // SAFETY: `frame1` was returned by `allocate` and not yet deallocated.
        unsafe { allocator.deallocate(frame1) };
        assert_eq!(allocator.allocate().unwrap(), frame1);
    }

    use proptest::prelude::*;

    proptest! {
        #[test]
        fn bitmap_allocator_uses_all_available_memory(mut bitmap in any::<Vec<u8>>()) {
            let free_frame_count = bitmap
                .iter()
                .copied()
                .map(u8::count_ones)
                .fold(0, |acc, x| acc + x as u64);

            // SAFETY: `bitmap` is a proptest-generated local array, not
            // backing any real memory; there's nothing else for its "free"
            // bits to conflict with.
            let mut allocator = unsafe { BitmapFrameAllocator::new(&mut bitmap) };
            let mut allocated_frames = std::collections::BTreeSet::new();

            // Check that all available frames could be allocated and are unique.
            for _i in 0..free_frame_count {
                let frame = allocator.allocate().unwrap();
                prop_assert!(allocated_frames.insert(frame));
            }

            // Check that the allocator fails when all memory is used.
            prop_assert_eq!(allocator.allocate(), None);
        }
    }
}
