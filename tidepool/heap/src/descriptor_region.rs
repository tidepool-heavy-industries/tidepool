//! Exact allocation starts in the active nursery and sealed OldSpace arenas.
//!
//! Region metadata describes allocation starts, not individual live-object
//! registrations. Allocate before promotion writes; keep even a failed partial
//! destination owned through native unwind. Only seal a complete copied prefix.

use crate::execution_descriptor::{DescriptorState, DescriptorTraceError, ObjectDescriptor};
use crate::gc::raw::DescriptorSpace;
use crate::managed_reference::{tag_of, tag_valid, untag};
use std::{cell::UnsafeCell, collections::HashMap, ops::Range, sync::Arc};

/// Admission of a managed edge to a region that stays put during this copy.
/// The owner has already checked the exact start and read the current header.
/// Preserve the distinction between an ordinary edge and a thunk result.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StableReference {
    Evaluated(usize),
    Updated(usize),
    Other(usize),
}

impl StableReference {
    pub fn checked(
        encoded: usize,
        descriptor: &ObjectDescriptor,
        state: DescriptorState,
    ) -> Result<Self, DescriptorTraceError> {
        if state == DescriptorState::Forwarded {
            return Err(DescriptorTraceError::ForwardedObject);
        }
        let tag = tag_of(encoded);
        if !tag_valid(tag, descriptor.kind(), state, descriptor.constructor_tag()) {
            return Err(DescriptorTraceError::InvalidManagedTag {
                address: untag(encoded),
                tag,
            });
        }
        Ok(match state {
            DescriptorState::Updated => Self::Updated(encoded),
            DescriptorState::Live if descriptor.kind().is_evaluated() => Self::Evaluated(encoded),
            _ => Self::Other(encoded),
        })
    }

    pub(crate) fn encoded(self) -> usize {
        match self {
            Self::Evaluated(word) | Self::Updated(word) | Self::Other(word) => word,
        }
    }

    pub(crate) fn update_target(self) -> Result<usize, DescriptorTraceError> {
        match self {
            // A stable update owns its own remembered slot. Crossing it here
            // could promote young objects assigned to sibling fixup.
            Self::Evaluated(word) | Self::Updated(word) => Ok(word),
            Self::Other(_) => Err(DescriptorTraceError::InvalidUpdatedTarget),
        }
    }
}

/// Collector-borrowed admission from the existing OldSpace owner.
///
/// # Safety
/// An admitted address is an exact initialized start with a valid header/tag,
/// backed by stable writable storage and pinned descriptors for the complete
/// collection/native unwind. No concurrent mutation or owner disposal occurs.
/// None means outside all owned allocations, not an invalid interior pointer.
pub unsafe trait DescriptorOldSpace {
    fn admit(&self, encoded: usize) -> Result<Option<StableReference>, DescriptorTraceError>;
}

/// Collector-borrowed SOURCE membership: the allocations one copy is
/// evacuating objects out of.
///
/// [`DescriptorOldSpace::admit`] proves a *stable* target and therefore
/// rejects a `Forwarded` header; a source space answers the opposite
/// question ("is this an object I am moving?"), where a forwarded header is
/// the expected in-progress state the copier itself wrote. Promotion's source
/// is one contiguous nursery range; compaction's is a set of retiring arenas.
/// Both drive the same Cheney loop.
///
/// # Safety
/// Every reported start is an exact initialized allocation start readable for
/// the returned extent, backed by stable writable storage with pinned
/// descriptors for the complete collection and native unwind. The reported
/// membership, storage bounds and byte total do not change during a copy.
pub unsafe trait DescriptorSourceSpace {
    /// `Ok(Some(available))` when `address` is an exact allocation start with
    /// `available` readable bytes from it, `Ok(None)` when it lies outside
    /// every source allocation, and `Err` when it points inside one without
    /// being a start.
    fn locate_start(&self, address: usize) -> Result<Option<usize>, DescriptorTraceError>;

    /// Whether the pointer-sized slot at `address` overlaps source storage.
    /// Root slots may not live in storage this copy is about to retire.
    fn covers_slot(&self, address: usize) -> bool;

    /// Whether `[start, end)` overlaps source storage, for the copier's
    /// source/destination disjointness proof.
    fn overlaps_range(&self, start: usize, end: usize) -> bool;

    /// Sealed bytes this source holds; the destination's size requirement.
    fn source_bytes(&self) -> usize;
}

/// Checked starts for one append-only nursery generation. A semispace
/// may be reused at the same address after a collection. The generation
/// separates those prefixes even when their bounds also coincide.
#[derive(Default)]
pub struct NurseryIndex {
    generation: u64,
    base: usize,
    words: usize,
    starts: Vec<u64>,
}

impl NurseryIndex {
    /// Within one generation, callers may append objects or change
    /// state in place. Replacing the prefix requires a new generation.
    pub fn update<'a>(
        &mut self,
        nursery: &[u64],
        generation: u64,
        mut resolve: impl FnMut(usize) -> Option<&'a ObjectDescriptor>,
    ) -> Result<(), DescriptorTraceError> {
        let base = nursery.as_ptr() as usize;
        if self.generation != generation || self.base != base || self.words > nursery.len() {
            self.starts.clear();
            self.words = 0;
            self.generation = generation;
            self.base = base;
        }
        let rows = nursery.len().div_ceil(64);
        self.starts
            .try_reserve(rows.saturating_sub(self.starts.len()))
            .map_err(|_| DescriptorTraceError::MetadataAllocation)?;
        self.starts.resize(rows, 0);
        while self.words < nursery.len() {
            let offset = self.words;
            let header = nursery[offset] as usize;
            let descriptor =
                resolve(header & !7).ok_or(DescriptorTraceError::UnknownDescriptor {
                    address: header & !7,
                })?;
            let available = (nursery.len() - offset) * 8;
            // SAFETY: the slice bounds the entire initialized object prefix.
            let state =
                unsafe { descriptor.state(nursery.as_ptr().add(offset).cast(), available)? };
            if state == DescriptorState::Forwarded {
                return Err(DescriptorTraceError::StateForKind {
                    state,
                    kind: descriptor.kind(),
                });
            }
            let extent = descriptor.allocation_extent() as usize;
            if extent < 16 || !extent.is_multiple_of(8) {
                return Err(DescriptorTraceError::InvalidRange);
            }
            self.starts[offset / 64] |= 1_u64 << (offset % 64);
            self.words += extent / 8;
        }
        Ok(())
    }

    pub(crate) fn range(&self) -> Range<usize> {
        self.base..self.base + self.words * 8
    }

    pub(crate) fn matches(&self, base: usize, used: usize, generation: u64) -> bool {
        self.generation == generation && self.base == base && self.words * 8 == used
    }

    /// Distinguish a non-nursery address from a malformed interior pointer.
    pub fn locate_start(&self, address: usize) -> Result<Option<usize>, DescriptorTraceError> {
        if !self.range().contains(&address) {
            return Ok(None);
        }
        let offset = address - self.base;
        if !offset.is_multiple_of(8) || self.starts[offset / 8 / 64] & (1 << (offset / 8 % 64)) == 0
        {
            return Err(DescriptorTraceError::InvalidManagedPointer { address });
        }
        Ok(Some(self.words * 8 - offset))
    }

    pub fn extend_roots(&self, work: &mut Vec<usize>) {
        let base = self.base;
        for (index, bits) in self.starts.iter().enumerate() {
            let mut bits = *bits;
            while bits != 0 {
                let word = index * 64 + bits.trailing_zeros() as usize;
                work.push(base + word * std::mem::size_of::<u64>());
                bits &= bits - 1;
            }
        }
    }
}

pub struct DescriptorArena {
    words: Box<[UnsafeCell<u64>]>,
    used: usize,
    starts: Vec<u64>,
    descriptors: ArenaDescriptors,
}

type LayoutIndex = HashMap<usize, Arc<ObjectDescriptor>>;

// Store as many owners as fit in the space of the spill table itself.
// Crossing this threshold changes lookup representation, never admission.
pub(crate) const INLINE_LAYOUTS: usize =
    std::mem::size_of::<LayoutIndex>() / std::mem::size_of::<Option<Arc<ObjectDescriptor>>>();

#[derive(Default)]
struct InlineLayouts([Option<Arc<ObjectDescriptor>>; INLINE_LAYOUTS]);

impl InlineLayouts {
    fn iter(&self) -> impl Iterator<Item = &ObjectDescriptor> {
        self.0.iter().map_while(Option::as_deref)
    }

    fn get(&self, header: usize) -> Option<&ObjectDescriptor> {
        self.iter()
            .find(|owner| owner.initial_header_word() == header)
    }

    /// Only distinct, authenticated owners enter here. The spill table
    /// was reserved before forwarding and must never grow during sealing.
    fn pin(
        &mut self,
        spill: &mut LayoutIndex,
        owner: &Arc<ObjectDescriptor>,
    ) -> Result<(), DescriptorTraceError> {
        if spill.is_empty() {
            if let Some(slot) = self.0.iter_mut().find(|slot| slot.is_none()) {
                *slot = Some(Arc::clone(owner));
                return Ok(());
            }
            if spill.capacity() <= INLINE_LAYOUTS {
                return Err(DescriptorTraceError::MetadataIntegrity);
            }
            for pinned in self.0.iter_mut().filter_map(Option::take) {
                spill.insert(pinned.initial_header_word(), pinned);
            }
        }
        if spill.len() == spill.capacity() {
            return Err(DescriptorTraceError::MetadataIntegrity);
        }
        spill.insert(owner.initial_header_word(), Arc::clone(owner));
        Ok(())
    }
}

/// A completed arena owns only the layouts that occur at its exact object starts.
enum ArenaDescriptors {
    Building(LayoutIndex),
    Inline(InlineLayouts),
    Indexed(LayoutIndex),
}

impl ArenaDescriptors {
    fn get(&self, header: usize) -> Option<&ObjectDescriptor> {
        match self {
            Self::Building(_) => None,
            Self::Inline(owners) => owners.get(header),
            Self::Indexed(owners) => owners.get(&header).map(Arc::as_ref),
        }
    }
}

impl DescriptorArena {
    /// Reserve allocation and exact-start scratch before any source forwarding.
    /// Installing this owner in OldSpace precedes handing its buffer to GC.
    pub fn reserve(
        bytes: usize,
        space: &mut DescriptorSpace,
    ) -> Result<Self, DescriptorTraceError> {
        let count = bytes
            .checked_add(7)
            .ok_or(DescriptorTraceError::InvalidRange)?
            / 8;
        let mut words = Vec::new();
        words
            .try_reserve_exact(count)
            .map_err(|_| DescriptorTraceError::MetadataAllocation)?;
        words.resize_with(count, || UnsafeCell::new(0));
        let mut starts = Vec::new();
        let bits = count.div_ceil(64);
        starts
            .try_reserve_exact(bits)
            .map_err(|_| DescriptorTraceError::MetadataAllocation)?;
        starts.resize(bits, 0);
        // A complete managed object occupies at least two words.
        let owners = space.reserve_arena_index(count / 2)?;
        Ok(Self {
            words: words.into_boxed_slice(),
            used: 0,
            starts,
            descriptors: ArenaDescriptors::Building(owners),
        })
    }

    /// Bytes of sealed objects this arena holds.
    pub fn bytes_used(&self) -> usize {
        self.used
    }

    pub fn allocation_range(&self) -> Range<usize> {
        let base = self.words.as_ptr() as usize;
        base..base + self.words.len() * 8
    }

    /// No managed address has been published yet. The collector fills this
    /// prefix while OldSpace keeps the allocation alive on both success/error.
    pub fn destination(&mut self) -> Result<&mut [u8], DescriptorTraceError> {
        if !matches!(self.descriptors, ArenaDescriptors::Building(_)) {
            return Err(DescriptorTraceError::MetadataIntegrity);
        }
        Ok(unsafe {
            std::slice::from_raw_parts_mut(self.words.as_mut_ptr().cast(), self.words.len() * 8)
        })
    }

    /// Validate headers and build exact starts without further allocation.
    /// Edges were checked by copying; this operation proves allocation shape.
    pub fn seal(
        &mut self,
        used: usize,
        space: &mut DescriptorSpace,
    ) -> Result<(), DescriptorTraceError> {
        self.seal_with(used, space, |_, _, _| Ok(()))
    }

    /// Visit a proven object while the destination is still private. A
    /// failed visit leaves the entire arena unsealed. The visitor may
    /// relocate payload pointers but must preserve headers and extents.
    pub(crate) fn seal_with(
        &mut self,
        used: usize,
        space: &mut DescriptorSpace,
        mut visit: impl FnMut(
            *mut u8,
            &ObjectDescriptor,
            DescriptorState,
        ) -> Result<(), DescriptorTraceError>,
    ) -> Result<(), DescriptorTraceError> {
        if used > self.words.len() * 8 || !used.is_multiple_of(8) {
            return Err(DescriptorTraceError::InvalidRange);
        }
        let ArenaDescriptors::Building(owners) = &mut self.descriptors else {
            return Err(DescriptorTraceError::MetadataIntegrity);
        };
        owners.clear();
        let mut inline = InlineLayouts::default();
        self.starts.fill(0);
        let mut offset = 0;
        while offset < used {
            let object = unsafe { self.words.as_mut_ptr().cast::<u8>().add(offset) };
            let header = unsafe { object.cast::<usize>().read() };
            let key = header & !7;
            let pinned = if owners.is_empty() {
                inline.get(key)
            } else {
                owners.get(&key).map(Arc::as_ref)
            };
            let descriptor = if let Some(pinned) = pinned {
                pinned
            } else {
                let owner = space
                    .descriptor_owner(key)
                    .ok_or(DescriptorTraceError::UnknownDescriptor { address: key })?;
                inline.pin(owners, owner)?;
                owner
            };
            let extent = descriptor.allocation_extent() as usize;
            let state = unsafe { descriptor.state(object, used - offset) }?;
            if state == DescriptorState::Forwarded {
                return Err(DescriptorTraceError::ForwardedObject);
            }
            if extent < 16 || !extent.is_multiple_of(8) || extent > used - offset {
                return Err(DescriptorTraceError::InvalidRange);
            }
            visit(object, descriptor, state)?;
            self.starts[offset / 8 / 64] |= 1 << (offset / 8 % 64);
            offset += extent;
        }
        let pins = std::mem::take(owners);
        self.descriptors = if pins.is_empty() {
            space.recycle_arena_index(pins);
            ArenaDescriptors::Inline(inline)
        } else {
            ArenaDescriptors::Indexed(pins)
        };
        self.used = used;
        Ok(())
    }

    /// Every distinct layout retained by this sealed copy.
    pub(crate) fn headers(&self) -> impl Iterator<Item = usize> + '_ {
        let (inline, indexed) = match &self.descriptors {
            ArenaDescriptors::Inline(owners) => (Some(owners), None),
            ArenaDescriptors::Indexed(pins) => (None, Some(pins)),
            ArenaDescriptors::Building(_) => (None, None),
        };
        inline
            .into_iter()
            .flat_map(InlineLayouts::iter)
            .map(ObjectDescriptor::initial_header_word)
            .chain(indexed.into_iter().flat_map(|pins| pins.keys().copied()))
    }

    /// Exact-start membership for an evacuating copy, with the readable
    /// extent bound. Deliberately header-free: an object this copy has
    /// already forwarded is still one of its own source objects, so unlike
    /// [`Self::admit`] a `Forwarded` state is not a failure here.
    pub fn locate_start(&self, address: usize) -> Result<Option<usize>, DescriptorTraceError> {
        let range = self.allocation_range();
        if !range.contains(&address) {
            return Ok(None);
        }
        let offset = address - range.start;
        if offset >= self.used
            || !offset.is_multiple_of(8)
            || self.starts[offset / 8 / 64] & (1 << (offset / 8 % 64)) == 0
        {
            return Err(DescriptorTraceError::InvalidManagedPointer { address });
        }
        Ok(Some(self.used - offset))
    }

    /// Visit every sealed object in allocation order with its pinned
    /// descriptor. [`Self::seal`] has already proven this walk; it allocates
    /// nothing, so a caller may run it after a copy, where nothing may fail.
    pub fn walk_sealed(
        &self,
        mut visit: impl FnMut(*mut u8, &ObjectDescriptor) -> Result<(), DescriptorTraceError>,
    ) -> Result<(), DescriptorTraceError> {
        let base = UnsafeCell::raw_get(self.words.as_ptr()).cast::<u8>();
        let mut offset = 0;
        while offset < self.used {
            // SAFETY: `offset` stays inside the sealed prefix, whose object
            // starts and extents `seal` validated against these descriptors.
            let object = unsafe { base.add(offset) };
            let header = unsafe { object.cast::<usize>().read() };
            let descriptor = self.descriptors.get(header & !7).ok_or(
                DescriptorTraceError::UnknownDescriptor {
                    address: header & !7,
                },
            )?;
            let extent = descriptor.allocation_extent() as usize;
            if extent < 16 || !extent.is_multiple_of(8) || extent > self.used - offset {
                return Err(DescriptorTraceError::InvalidRange);
            }
            visit(object, descriptor)?;
            offset += extent;
        }
        Ok(())
    }
}

// SAFETY: an arena's allocation and descriptor owners remain pinned throughout
// the collector borrow. Read mutable state only after proving the exact start.
unsafe impl DescriptorOldSpace for DescriptorArena {
    fn admit(&self, encoded: usize) -> Result<Option<StableReference>, DescriptorTraceError> {
        let range = self.allocation_range();
        let address = untag(encoded);
        if !range.contains(&address) {
            return Ok(None);
        }
        let offset = address - range.start;
        if offset >= self.used
            || !offset.is_multiple_of(8)
            || self.starts[offset / 8 / 64] & (1 << (offset / 8 % 64)) == 0
        {
            return Err(DescriptorTraceError::InvalidManagedPointer { address });
        }
        let header = unsafe { (address as *const usize).read() };
        let descriptor =
            self.descriptors
                .get(header & !7)
                .ok_or(DescriptorTraceError::UnknownDescriptor {
                    address: header & !7,
                })?;
        let state = unsafe { descriptor.state(address as *const u8, self.used - offset) }?;
        StableReference::checked(encoded, descriptor, state).map(Some)
    }
}

// SAFETY: an arena's allocation is stable for the duration of a collector
// borrow, and its sealed starts/extents were proven by `seal`.
unsafe impl DescriptorSourceSpace for DescriptorArena {
    fn locate_start(&self, address: usize) -> Result<Option<usize>, DescriptorTraceError> {
        DescriptorArena::locate_start(self, address)
    }

    fn covers_slot(&self, address: usize) -> bool {
        self.overlaps_range(
            address,
            address.saturating_add(std::mem::size_of::<*mut u8>()),
        )
    }

    fn overlaps_range(&self, start: usize, end: usize) -> bool {
        let range = self.allocation_range();
        start < range.end && range.start < end
    }

    fn source_bytes(&self) -> usize {
        self.used
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::execution_descriptor::ObjectKind;
    use tidepool_repr::execution_schema::{testing, RuntimeRep, StorageLayout};

    fn leaf() -> Arc<ObjectDescriptor> {
        Arc::new(
            ObjectDescriptor::constructor(
                1,
                StorageLayout::for_reps(&testing::target(), &[]).unwrap(),
                None,
            )
            .unwrap(),
        )
    }

    #[test]
    fn nursery_index_visits_each_object_once_and_rejects_stale_exports() {
        use crate::gc::evacuate::MachineSpaces;
        let layout = leaf();
        let extent = layout.allocation_extent() as usize;
        let bytes = 257 * extent;
        let mut nursery = vec![0u64; bytes / 8];
        let base = nursery.as_mut_ptr().cast::<u8>();
        for offset in (0..bytes).step_by(extent) {
            // SAFETY: each chunk is an aligned fieldless constructor.
            unsafe { layout.initialize_header(base.add(offset)) };
        }
        let generation = 9;
        for (size, epoch) in [
            (bytes, generation + 1),
            (bytes - extent, generation),
            (bytes, generation),
        ] {
            let mut index = NurseryIndex::default();
            let mut visits = 0;
            for length in [extent, 128 * extent, bytes, bytes] {
                index
                    .update(&nursery[..length / 8], generation, |key| {
                        visits += 1;
                        (key == layout.initial_header_word()).then_some(layout.as_ref())
                    })
                    .unwrap();
                assert_eq!(visits, length / extent);
            }
            // SAFETY: storage and layout stay pinned and exclusively available
            // across the handoff, including the mismatched epoch/size controls.
            let source = unsafe { MachineSpaces::for_export(index, base, size, epoch, &[]) };
            if size != bytes || epoch != generation {
                assert!(matches!(
                    source,
                    Err(DescriptorTraceError::MetadataIntegrity)
                ));
                continue;
            }
            let source = source.unwrap();
            assert_eq!(
                source.locate_start(base as usize + bytes - extent).unwrap(),
                Some(extent)
            );
            assert_eq!(source.locate_start(base as usize + bytes).unwrap(), None);
            assert!(matches!(
                source.locate_start(base as usize + 8),
                Err(DescriptorTraceError::InvalidManagedPointer { .. })
            ));
            assert!(source.covers_slot(base as usize));
            assert!(source.overlaps_range(base as usize + bytes - 1, base as usize + bytes + 8));
        }
    }

    #[test]
    fn arena_retains_only_descriptors_of_sealed_objects() {
        let library: Vec<_> = (0..1024).map(|_| leaf()).collect();
        let held = Arc::downgrade(&library[17]);
        let unrelated = Arc::downgrade(&library[33]);
        let extent = library[17].allocation_extent() as usize;
        let mut space = DescriptorSpace::new(library.iter().cloned()).unwrap();
        let mut arena = DescriptorArena::reserve(extent * 2, &mut space).unwrap();
        for object in arena.destination().unwrap().chunks_exact_mut(extent) {
            // SAFETY: each chunk holds one complete, fieldless constructor.
            unsafe { library[17].initialize_header(object.as_mut_ptr()) };
        }
        arena.seal(extent * 2, &mut space).unwrap();
        assert!(matches!(arena.descriptors, ArenaDescriptors::Inline(_)));
        drop(space);
        drop(library);
        assert_eq!(
            unrelated.strong_count(),
            0,
            "an unrelated layout survived the library"
        );
        assert_eq!(
            held.strong_count(),
            1,
            "two values share one descriptor owner"
        );
        let base = arena.allocation_range().start;
        assert_eq!(
            arena.admit(base | 1).unwrap(),
            Some(StableReference::Evaluated(base | 1))
        );
        assert_eq!(
            arena.admit((base + extent) | 1).unwrap(),
            Some(StableReference::Evaluated((base + extent) | 1))
        );
        drop(arena);
        assert_eq!(held.strong_count(), 0);
    }

    #[test]
    fn small_arenas_do_not_capture_the_spill_table() {
        let library: Vec<_> = (0..1024).map(|_| leaf()).collect();
        let extent = library[0].allocation_extent() as usize;
        let mut space = DescriptorSpace::new(library.iter().cloned()).unwrap();
        let mut copies = Vec::new();
        // Inline copies return their reservation for later large promotions.
        for (reserved, count) in [(515, 1), (6, 3), (515, 0), (12, 4)] {
            let mut arena = DescriptorArena::reserve(extent * reserved, &mut space).unwrap();
            for (object, descriptor) in arena
                .destination()
                .unwrap()
                .chunks_exact_mut(extent)
                .zip(&library[..count])
            {
                // SAFETY: each chunk is one fieldless constructor.
                unsafe { descriptor.initialize_header(object.as_mut_ptr()) };
            }
            arena.seal(extent * count, &mut space).unwrap();
            assert_eq!(arena.headers().count(), count);
            if let ArenaDescriptors::Indexed(layouts) = &arena.descriptors {
                assert_eq!(
                    layouts.capacity(),
                    0,
                    "{count} object copy kept the spill table"
                );
            }
            copies.push(arena);
        }
        let distinct = INLINE_LAYOUTS + 1;
        let mut spill = DescriptorArena::reserve(extent * distinct, &mut space).unwrap();
        for (chunk, owner) in spill
            .destination()
            .unwrap()
            .chunks_exact_mut(extent)
            .zip(&library)
        {
            // SAFETY: each chunk holds a complete fieldless constructor.
            unsafe { owner.initialize_header(chunk.as_mut_ptr()) };
        }
        spill.seal(extent * distinct, &mut space).unwrap();
        let ArenaDescriptors::Indexed(map) = &spill.descriptors else {
            panic!("more layouts than fit inline must spill");
        };
        assert_eq!(map.len(), distinct);
        assert_eq!(
            map.capacity(),
            LayoutIndex::with_capacity(distinct).capacity(),
            "a small spill retained the large-copy reservation"
        );
        let next = DescriptorArena::reserve(extent * 515, &mut space).unwrap();
        assert!(
            matches!(&next.descriptors, ArenaDescriptors::Building(map) if map.is_empty() && map.capacity() >= 515)
        );
        for copy in &mut copies {
            assert!(matches!(
                copy.destination(),
                Err(DescriptorTraceError::MetadataIntegrity)
            ));
        }
    }

    #[test]
    fn spill_preserves_the_exact_owners_and_accepts_duplicates_at_capacity() {
        let index = LayoutIndex::with_capacity(INLINE_LAYOUTS + 1);
        let distinct = index.capacity();
        let library: Vec<_> = (0..distinct).map(|_| leaf()).collect();
        let extent = library[0].allocation_extent() as usize;
        let mut space = DescriptorSpace::new(library.iter().cloned()).unwrap();
        let mut arena = DescriptorArena::reserve(2 * distinct * extent, &mut space).unwrap();
        assert!(
            matches!(&arena.descriptors, ArenaDescriptors::Building(map) if map.capacity() == distinct)
        );
        for (object, owner) in arena
            .destination()
            .unwrap()
            .chunks_exact_mut(extent)
            .zip(library.iter().chain(library.iter().rev()))
        {
            // SAFETY: the chunks match the descriptor extent exactly.
            unsafe { owner.initialize_header(object.as_mut_ptr()) };
        }
        arena.seal(2 * distinct * extent, &mut space).unwrap();
        drop(space);
        assert_eq!(arena.headers().count(), distinct);
        let mut seen = 0;
        let mut expected = library.iter().chain(library.iter().rev());
        arena
            .walk_sealed(|_, descriptor| {
                let owner = expected.next().unwrap();
                assert!(std::ptr::eq(descriptor, owner.as_ref()));
                assert_eq!(Arc::strong_count(owner), 2);
                seen += 1;
                Ok(())
            })
            .unwrap();
        assert_eq!(seen, 2 * distinct);
        drop(arena);
        assert!(library.iter().all(|owner| Arc::strong_count(owner) == 1));
    }

    #[test]
    fn seal_authenticates_every_distinct_descriptor_before_publication() {
        let a = leaf();
        let b = leaf();
        let missing = leaf();
        let extent = a.allocation_extent() as usize;
        let mut space = DescriptorSpace::new([a.clone(), b.clone()]).unwrap();
        let mut arena = DescriptorArena::reserve(extent * 4, &mut space).unwrap();
        let fill = |arena: &mut DescriptorArena, last: &ObjectDescriptor| {
            for (object, desc) in arena
                .destination()
                .unwrap()
                .chunks_exact_mut(extent)
                .zip([&*a, &*b, &*a, last])
            {
                // SAFETY: one complete constructor per chunk.
                unsafe { desc.initialize_header(object.as_mut_ptr()) };
            }
        };
        fill(&mut arena, &missing);
        assert_eq!(
            arena.seal(extent * 4, &mut space),
            Err(DescriptorTraceError::UnknownDescriptor {
                address: missing.initial_header_word()
            })
        );
        assert_eq!(arena.bytes_used(), 0);
        assert_eq!(arena.headers().count(), 0);

        fill(&mut arena, &b);
        arena.seal(extent * 4, &mut space).unwrap();
        drop(space);
        let mut actual = arena.headers().collect::<Vec<_>>();
        let mut expected = [a.initial_header_word(), b.initial_header_word()];
        expected.sort_unstable();
        actual.sort_unstable();
        assert_eq!(actual, expected);
        assert_eq!(Arc::strong_count(&a), 2);
        assert_eq!(Arc::strong_count(&b), 2);
        assert_eq!(
            arena.seal(0, &mut DescriptorSpace::new([]).unwrap()),
            Err(DescriptorTraceError::MetadataIntegrity)
        );
    }

    #[test]
    fn w5_a5_region_rejects_descriptor_shaped_interior_words() {
        let descriptor = Arc::new(
            ObjectDescriptor::constructor(
                1,
                StorageLayout::for_reps(&testing::target(), &[RuntimeRep::Address]).unwrap(),
                None,
            )
            .unwrap(),
        );
        let mut space = DescriptorSpace::new([Arc::clone(&descriptor)]).unwrap();
        let mut arena = DescriptorArena::reserve(32, &mut space).unwrap();
        let base = arena.destination().unwrap().as_mut_ptr();
        unsafe {
            descriptor.initialize_header(base);
            // A scalar word can equal a pinned descriptor. Only the allocation
            // walk, not header-looking content, establishes an object start.
            base.add(8)
                .cast::<usize>()
                .write(descriptor.initial_header_word());
            descriptor.initialize_header(base.add(16));
        }
        arena.seal(32, &mut space).unwrap();
        assert_eq!(
            arena.admit(base as usize | 1).unwrap(),
            Some(StableReference::Evaluated(base as usize | 1))
        );
        assert!(matches!(
            arena.admit(base as usize + 8),
            Err(DescriptorTraceError::InvalidManagedPointer { .. })
        ));
        assert!(matches!(
            arena.admit(base as usize | 2),
            Err(DescriptorTraceError::InvalidManagedTag { .. })
        ));
        assert_eq!(descriptor.kind(), ObjectKind::Constructor);
    }
}
