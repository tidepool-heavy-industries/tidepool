//! Evacuation: copying the graph reachable from one reference out of a live
//! machine's heap into a detached, sealed [`Parcel`], and later copying that
//! parcel into another machine's heap.
//!
//! Both halves are the ordinary Cheney copier (`raw.rs`). What differs from a
//! collection: the source keeps running afterwards, so every forwarding word
//! the export writes into the source is logged and restored before the
//! parcel is handed out; the destination is sized for the reachable subgraph,
//! not the whole source; and external payloads (byte arrays, boxed arrays)
//! are copied into parcel-owned storage so the parcel carries everything the
//! graph needs except static regions and code, whose owners accompany the
//! parcel's instance manifest at the machine boundary.
//!
//! A parcel never contains a continuation or an object under evaluation:
//! [`Parcel::check_transferable`] refuses both, so a value crosses machines
//! only at a quiescent point.

use crate::descriptor_region::{DescriptorArena, DescriptorOldSpace, DescriptorSourceSpace};
use crate::execution_descriptor::{
    DescriptorState, DescriptorTraceError, ObjectDescriptor, ObjectKind,
};
use crate::external_storage::{
    ExternalPayloadOwner, ExternalPointerSlots, ExternalStorageKind, ExternalStorageValidationError,
};
use crate::gc::raw::{
    copy_reachable_from_space, prepare_descriptor_copy_from_space, CopyResult, DescriptorSpace,
};
use crate::managed_reference::untag;
use std::cell::RefCell;
use std::collections::HashMap;

/// The shape of one external payload as its owning ledger records it, so an
/// export can copy exactly the published bytes.
#[derive(Clone, Copy, Debug)]
pub struct PayloadShape {
    pub kind: ExternalStorageKind,
    pub logical_len: usize,
    /// Alignment of the byte payload; boxed arrays are pointer aligned.
    pub align: usize,
}

/// A ledger that can describe its payloads for export. The data itself is
/// read from the published pointer: the length prefix at `published`, then
/// `logical_len` bytes (Bytes) or `logical_len` pointer slots (BoxedArray).
pub trait PayloadExporter {
    fn shape(
        &self,
        published: *mut u8,
        expected: ExternalStorageKind,
    ) -> Result<PayloadShape, ExternalStorageValidationError>;
}

/// One external payload a parcel owns: the same `[len][data...]` layout a
/// machine ledger publishes, so the copier can expand it like any payload.
pub struct ParcelPayload {
    shape: PayloadShape,
    words: Box<[u64]>,
}

impl ParcelPayload {
    fn data_words(shape: PayloadShape) -> Result<usize, DescriptorTraceError> {
        let bytes = match shape.kind {
            ExternalStorageKind::Bytes => shape.logical_len,
            ExternalStorageKind::BoxedArray => shape
                .logical_len
                .checked_mul(std::mem::size_of::<*mut u8>())
                .ok_or(DescriptorTraceError::InvalidRange)?,
        };
        Ok(bytes.div_ceil(8))
    }

    /// Copy a payload out of the source ledger's published storage.
    ///
    /// # Safety
    /// `published` names a live payload of `shape` in the source ledger.
    unsafe fn copy_from(
        published: *mut u8,
        shape: PayloadShape,
    ) -> Result<Self, DescriptorTraceError> {
        let data = Self::data_words(shape)?;
        let mut words = Vec::new();
        words
            .try_reserve_exact(data + 1)
            .map_err(|_| DescriptorTraceError::MetadataAllocation)?;
        words.resize(data + 1, 0);
        words[0] = shape.logical_len as u64;
        let bytes = match shape.kind {
            ExternalStorageKind::Bytes => shape.logical_len,
            ExternalStorageKind::BoxedArray => data * 8,
        };
        std::ptr::copy_nonoverlapping(
            published.add(8),
            words.as_mut_ptr().add(1).cast::<u8>(),
            bytes,
        );
        Ok(Self {
            shape,
            words: words.into_boxed_slice(),
        })
    }

    pub fn shape(&self) -> PayloadShape {
        self.shape
    }

    /// The parcel-owned published pointer: the length prefix, data after it.
    pub fn published(&self) -> *mut u8 {
        self.words.as_ptr().cast_mut().cast()
    }

    /// The payload bytes after the length prefix, `logical_len` bytes for a
    /// byte array or `logical_len` pointer-sized slots for a boxed array.
    pub fn data(&self) -> &[u8] {
        let bytes = match self.shape.kind {
            ExternalStorageKind::Bytes => self.shape.logical_len,
            ExternalStorageKind::BoxedArray => self.shape.logical_len * 8,
        };
        // SAFETY: `words` holds the prefix word plus at least `bytes` bytes.
        unsafe { std::slice::from_raw_parts(self.words.as_ptr().add(1).cast::<u8>(), bytes) }
    }

    fn slots(&self) -> ExternalPointerSlots {
        let count = match self.shape.kind {
            ExternalStorageKind::Bytes => 0,
            ExternalStorageKind::BoxedArray => self.shape.logical_len,
        };
        // SAFETY: the boxed words after the prefix are `count` aligned slots
        // owned by this payload for its whole life.
        unsafe {
            ExternalPointerSlots::from_validated(
                self.words.as_ptr().cast_mut().add(1).cast::<*mut u8>(),
                count,
            )
        }
    }
}

/// A sealed, self-contained copy of one reachable graph, detached from every
/// machine. Static references inside it are shared addresses; everything
/// else lives in the parcel's own arena and payloads. Sent between threads
/// as a value; imported once.
pub struct Parcel {
    arena: DescriptorArena,
    /// The evacuated roots, in the order they were given: each a tagged
    /// address inside `arena`, a shared static address, or 0 for a null
    /// reference. The first is the value; the rest are the import slots the
    /// value's images depend on.
    roots: Vec<usize>,
    payloads: Vec<ParcelPayload>,
    externals: usize,
}

// SAFETY: a parcel's arena and payloads are owned allocations no machine
// references; descriptors are shared immutable `Arc`s. Nothing reads or
// writes the parcel between its export and its import.
unsafe impl Send for Parcel {}

impl Parcel {
    /// The value's root (the first root given to the export).
    pub fn root(&self) -> usize {
        self.roots.first().copied().unwrap_or(0)
    }

    pub fn roots(&self) -> &[usize] {
        &self.roots
    }

    /// Every distinct header word an object in the arena carries.
    pub fn headers(&self) -> impl Iterator<Item = usize> + '_ {
        self.arena.headers()
    }

    /// Every distinct address the parcel refers to outside its own arena: a
    /// root or an object field naming a static region (null excluded). The
    /// importer resolves each to the image that owns the region.
    pub fn static_references(&self) -> Result<Vec<usize>, DescriptorTraceError> {
        let range = self.arena.allocation_range();
        let mut found: Vec<usize> = Vec::new();
        let mut note = |encoded: usize| -> Result<(), DescriptorTraceError> {
            let address = untag(encoded);
            if address == 0 || range.contains(&address) || found.contains(&address) {
                return Ok(());
            }
            found
                .try_reserve(1)
                .map_err(|_| DescriptorTraceError::MetadataAllocation)?;
            found.push(address);
            Ok(())
        };
        for &root in &self.roots {
            note(root)?;
        }
        self.arena.walk_sealed(|object, descriptor| {
            if descriptor.external_kind().is_some() {
                return Ok(());
            }
            let extent = descriptor.allocation_extent() as usize;
            let mut error = None;
            // SAFETY: walk_sealed proved the object start and extent.
            unsafe {
                descriptor.for_each_trace_slot(object, extent, |slot| {
                    if error.is_some() {
                        return;
                    }
                    let value = std::ptr::read(slot) as usize;
                    if let Err(failure) = note(value) {
                        error = Some(failure);
                    }
                })?;
            }
            error.map_or(Ok(()), Err)
        })?;
        Ok(found)
    }

    pub fn bytes(&self) -> usize {
        self.arena.bytes_used()
    }

    pub fn payloads(&self) -> &[ParcelPayload] {
        &self.payloads
    }

    /// Number of external objects in the arena, the copier's payload
    /// scratch bound on import.
    pub fn externals(&self) -> usize {
        self.externals
    }

    /// Refuse a parcel that could not be a settled value: a continuation is a
    /// parked frame of its machine, and an object under evaluation belongs
    /// to a running thread.
    pub fn check_transferable(&self) -> Result<(), DescriptorTraceError> {
        let range = self.arena.allocation_range();
        let used = self.arena.bytes_used();
        self.arena.walk_sealed(|object, descriptor| {
            let address = object as usize;
            if descriptor.kind() == ObjectKind::Continuation {
                return Err(DescriptorTraceError::ContinuationInParcel { address });
            }
            // SAFETY: walk_sealed proved the object start and extent.
            let state = unsafe { descriptor.state(object, used - (address - range.start)) }?;
            if state == DescriptorState::Evaluating {
                return Err(DescriptorTraceError::EvaluatingInParcel { address });
            }
            Ok(())
        })
    }

    /// Point every external object in the arena at the payload `map` names
    /// for its current published pointer. The importer calls this after it
    /// registered each parcel payload with the destination ledger, so the
    /// copier expands payloads the destination authenticates.
    ///
    /// # Safety
    /// The parcel is sealed and no copy is in progress.
    pub unsafe fn rewrite_payloads(
        &mut self,
        map: &HashMap<usize, *mut u8>,
    ) -> Result<(), DescriptorTraceError> {
        rewrite_payload_slots(&self.arena, map)
    }

    /// Copy this parcel's graph into `destination` (an arena the importing
    /// machine reserved for `self.bytes()` with its own descriptors), and
    /// return the root as a reference into that arena. `admitted` and
    /// `external` are the destination machine's; the parcel's arena is the
    /// consumed source and must not be imported twice.
    ///
    /// # Safety
    /// The destination machine is quiescent and exclusively borrowed;
    /// `rewrite_payloads` already pointed the parcel at payloads the
    /// destination ledger owns.
    pub unsafe fn import_into(
        &mut self,
        destination: &mut DescriptorArena,
        descriptors: &mut DescriptorSpace,
        admitted: Option<&dyn DescriptorOldSpace>,
        external: &dyn ExternalPayloadOwner,
    ) -> Result<(Vec<usize>, CopyResult), DescriptorTraceError> {
        let mut slots: Vec<*mut u8> = self.roots.iter().map(|&root| root as *mut u8).collect();
        let root_ptrs: Vec<*mut *mut u8> =
            slots.iter_mut().map(|slot| slot as *mut *mut u8).collect();
        let copied = prepare_descriptor_copy_from_space(
            &root_ptrs,
            &self.arena,
            self.externals,
            destination.destination()?,
            descriptors,
        )?
        .copy(admitted, Some(external))?;
        destination.seal(copied.bytes_copied, descriptors)?;
        Ok((
            slots.into_iter().map(|slot| slot as usize).collect(),
            copied,
        ))
    }
}

/// Rewrite the published payload pointer of every external object in
/// `arena` through `map`; an external object whose pointer the map does not
/// name is an integrity failure.
unsafe fn rewrite_payload_slots(
    arena: &DescriptorArena,
    map: &HashMap<usize, *mut u8>,
) -> Result<(), DescriptorTraceError> {
    arena.walk_sealed(|object, descriptor| {
        if descriptor.external_kind().is_none() {
            return Ok(());
        }
        let extent = descriptor.allocation_extent() as usize;
        let slot = descriptor.external_payload_slot(object, extent)?;
        let published = std::ptr::read(slot) as usize;
        let replacement = map
            .get(&published)
            .ok_or(DescriptorTraceError::MetadataIntegrity)?;
        std::ptr::write(slot, *replacement);
        Ok(())
    })
}

/// The payload owner an export hands the copier: every source payload it is
/// asked about is copied into parcel storage first, and the copier then
/// relocates the slots of the copy, never the source's.
struct ExportPayloads<'a> {
    exporter: &'a dyn PayloadExporter,
    copies: RefCell<Vec<ParcelPayload>>,
    index: RefCell<HashMap<usize, usize>>,
    failure: RefCell<Option<DescriptorTraceError>>,
}

impl ExportPayloads<'_> {
    fn copy_or_find(
        &self,
        published: *mut u8,
        expected: ExternalStorageKind,
    ) -> Result<usize, ExternalStorageValidationError> {
        if let Some(&index) = self.index.borrow().get(&(published as usize)) {
            return Ok(index);
        }
        let shape = self.exporter.shape(published, expected)?;
        // SAFETY: the exporter authenticated `published` as a live payload of
        // this shape in the source ledger, which no mutator touches during
        // the export.
        let copy = unsafe { ParcelPayload::copy_from(published, shape) }.map_err(|error| {
            *self.failure.borrow_mut() = Some(error);
            ExternalStorageValidationError::BookkeepingAllocation
        })?;
        let mut copies = self.copies.borrow_mut();
        copies
            .try_reserve(1)
            .map_err(|_| ExternalStorageValidationError::BookkeepingAllocation)?;
        let index = copies.len();
        copies.push(copy);
        self.index
            .borrow_mut()
            .try_reserve(1)
            .map_err(|_| ExternalStorageValidationError::BookkeepingAllocation)?;
        self.index.borrow_mut().insert(published as usize, index);
        Ok(index)
    }

    fn map(&self) -> HashMap<usize, *mut u8> {
        let copies = self.copies.borrow();
        self.index
            .borrow()
            .iter()
            .map(|(&published, &index)| (published, copies[index].published()))
            .collect()
    }
}

// SAFETY: the returned slots live in parcel-owned boxed storage that is
// neither freed nor resized while the copy borrows this owner; one published
// source pointer always maps to the same copy.
unsafe impl ExternalPayloadOwner for ExportPayloads<'_> {
    fn slots(
        &self,
        published: *mut u8,
        expected: ExternalStorageKind,
    ) -> Result<ExternalPointerSlots, ExternalStorageValidationError> {
        let index = self.copy_or_find(published, expected)?;
        Ok(self.copies.borrow()[index].slots())
    }
}

/// Bounds from the same reachability pass that discovers images and
/// roots. A forwarded thunk needs an undo record even when it points
/// directly to static storage and contributes no destination bytes.
#[derive(Clone, Copy, Debug, Default)]
pub struct ExportLayout {
    pub(super) bytes: usize,
    pub(super) forwards: usize,
    pub(super) updated: usize,
    pub(super) externals: usize,
}

fn check_transferable_object(
    address: usize,
    descriptor: &ObjectDescriptor,
    state: DescriptorState,
) -> Result<(), DescriptorTraceError> {
    match state {
        DescriptorState::Evaluating => Err(DescriptorTraceError::EvaluatingInParcel { address }),
        DescriptorState::Forwarded => Err(DescriptorTraceError::ForwardedObject),
        _ if descriptor.kind() == ObjectKind::Continuation => {
            Err(DescriptorTraceError::ContinuationInParcel { address })
        }
        DescriptorState::Updated | DescriptorState::Live => Ok(()),
    }
}

impl ExportLayout {
    /// Include each distinct reachable heap object once, excluding null
    /// and static references. Shared payloads can have several wrappers.
    pub fn include(
        &mut self,
        address: usize,
        descriptor: &ObjectDescriptor,
        state: DescriptorState,
    ) -> Result<(), DescriptorTraceError> {
        check_transferable_object(address, descriptor, state)?;
        let forwards = self
            .forwards
            .checked_add(1)
            .ok_or(DescriptorTraceError::InvalidRange)?;
        if state == DescriptorState::Updated {
            self.updated += 1;
        } else {
            self.bytes = self
                .bytes
                .checked_add(descriptor.allocation_extent() as usize)
                .ok_or(DescriptorTraceError::InvalidRange)?;
            self.externals += usize::from(descriptor.external_kind().is_some());
        }
        self.forwards = forwards;
        Ok(())
    }
}

/// Export one graph into a fresh parcel with one physical copy. Every
/// forwarding write is restored on both success and refusal. Layout
/// bounds govern reservation only. The copier still checks each write.
///
/// # Safety
/// The source machine is quiescent and exclusively borrowed throughout
/// discovery and copying: no generated frame or mutator runs.
pub unsafe fn export_reachable(
    roots: &[usize],
    layout: ExportLayout,
    source: &dyn DescriptorSourceSpace,
    descriptors: &mut DescriptorSpace,
    exporter: &dyn PayloadExporter,
) -> Result<Parcel, DescriptorTraceError> {
    let payloads = ExportPayloads {
        exporter,
        copies: RefCell::new(Vec::new()),
        index: RefCell::new(HashMap::new()),
        failure: RefCell::new(None),
    };
    let mut arena = DescriptorArena::reserve(layout.bytes, descriptors)?;
    let mut slots: Vec<*mut u8> = roots.iter().map(|&root| root as *mut u8).collect();
    let root_ptrs: Vec<*mut *mut u8> = slots.iter_mut().map(|slot| slot as *mut *mut u8).collect();
    let outcome = copy_reachable_from_space(
        &root_ptrs,
        source,
        layout,
        arena.destination()?,
        descriptors,
        &payloads,
    );
    match outcome {
        Ok(copied) => {
            arena.seal(copied.bytes_copied, descriptors)?;
            let map = payloads.map();
            rewrite_payload_slots(&arena, &map)?;
            let mut externals = 0;
            arena.walk_sealed(|_, descriptor| {
                externals += usize::from(descriptor.external_kind().is_some());
                Ok(())
            })?;
            let parcel = Parcel {
                arena,
                roots: slots.iter().map(|&slot| slot as usize).collect(),
                payloads: payloads.copies.into_inner(),
                externals,
            };
            parcel.check_transferable()?;
            Ok(parcel)
        }
        Err(DescriptorTraceError::ExternalPayload(
            ExternalStorageValidationError::BookkeepingAllocation,
        )) if payloads.failure.borrow().is_some() => Err(payloads
            .failure
            .into_inner()
            .unwrap_or(DescriptorTraceError::MetadataAllocation)),
        Err(error) => Err(error),
    }
}

/// The live nursery of a machine as a copy source: exact object starts found
/// by one walk, so the copier can locate any nursery pointer.
pub struct NurseryView {
    start: usize,
    used: usize,
    starts: Vec<u64>,
}

impl NurseryView {
    /// Walk the initialized nursery prefix once, proving every object start
    /// against `descriptors`, and count its external objects.
    ///
    /// # Safety
    /// `start..start+used` is the machine's initialized nursery prefix and
    /// `descriptors` pins every layout in it.
    pub unsafe fn walk(
        descriptors: &DescriptorSpace,
        start: *const u8,
        used: usize,
    ) -> Result<(Self, usize), DescriptorTraceError> {
        if !used.is_multiple_of(8) {
            return Err(DescriptorTraceError::InvalidRange);
        }
        let mut starts = Vec::new();
        let words = (used / 8).div_ceil(64);
        starts
            .try_reserve_exact(words)
            .map_err(|_| DescriptorTraceError::MetadataAllocation)?;
        starts.resize(words, 0);
        let mut externals = 0;
        let mut offset = 0;
        while offset < used {
            let object = start.add(offset);
            let header = std::ptr::read(object.cast::<usize>()) & !7;
            let descriptor = descriptors
                .live_descriptor(header)
                .ok_or(DescriptorTraceError::UnknownDescriptor { address: header })?;
            let extent = descriptor.allocation_extent() as usize;
            if extent < 16 || !extent.is_multiple_of(8) || extent > used - offset {
                return Err(DescriptorTraceError::InvalidRange);
            }
            starts[offset / 8 / 64] |= 1 << (offset / 8 % 64);
            externals += usize::from(descriptor.external_kind().is_some());
            offset += extent;
        }
        Ok((
            Self {
                start: start as usize,
                used,
                starts,
            },
            externals,
        ))
    }
}

/// Everything a machine's graph can live in besides static regions: its
/// nursery and its old-space arenas. The export source.
pub struct MachineSpaces<'a> {
    pub nursery: NurseryView,
    pub arenas: &'a [DescriptorArena],
}

// SAFETY: the machine is quiescent and exclusively borrowed for the export;
// the nursery walk proved every start and extent, and the arenas' sealed
// metadata proves theirs. Neither moves during the copy.
unsafe impl DescriptorSourceSpace for MachineSpaces<'_> {
    fn locate_start(&self, address: usize) -> Result<Option<usize>, DescriptorTraceError> {
        let nursery = &self.nursery;
        if address >= nursery.start && address < nursery.start + nursery.used {
            let offset = address - nursery.start;
            if !offset.is_multiple_of(8)
                || nursery.starts[offset / 8 / 64] & (1 << (offset / 8 % 64)) == 0
            {
                return Err(DescriptorTraceError::InvalidManagedPointer { address });
            }
            return Ok(Some(nursery.used - offset));
        }
        for arena in self.arenas {
            if let Some(available) = arena.locate_start(address)? {
                return Ok(Some(available));
            }
        }
        Ok(None)
    }

    fn covers_slot(&self, address: usize) -> bool {
        self.overlaps_range(
            address,
            address.saturating_add(std::mem::size_of::<*mut u8>()),
        )
    }

    fn overlaps_range(&self, start: usize, end: usize) -> bool {
        let nursery = &self.nursery;
        if start < nursery.start + nursery.used && nursery.start < end {
            return true;
        }
        self.arenas.iter().any(|arena| {
            let range = arena.allocation_range();
            start < range.end && range.start < end
        })
    }

    fn source_bytes(&self) -> usize {
        self.nursery.used
            + self
                .arenas
                .iter()
                .map(DescriptorArena::bytes_used)
                .sum::<usize>()
    }
}

/// Whether `encoded` names an address inside `spaces` at all (not whether it
/// is an exact start); an exported root outside both is static or null.
pub fn names_machine_storage(spaces: &MachineSpaces<'_>, encoded: usize) -> bool {
    let address = untag(encoded);
    spaces.covers_slot(address)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::sync::Arc;
    use tidepool_repr::execution_schema::testing;

    struct CountingPayloads {
        payloads: Vec<(PayloadShape, Box<[u64]>)>,
        calls: Cell<usize>,
    }

    impl PayloadExporter for CountingPayloads {
        fn shape(
            &self,
            published: *mut u8,
            expected: ExternalStorageKind,
        ) -> Result<PayloadShape, ExternalStorageValidationError> {
            self.calls.set(self.calls.get() + 1);
            let (shape, words) = self
                .payloads
                .iter()
                .find(|(_, words)| words.as_ptr().cast::<u8>() == published.cast_const())
                .ok_or(ExternalStorageValidationError::Untracked(
                    published as usize,
                ))?;
            if shape.kind != expected {
                return Err(ExternalStorageValidationError::KindMismatch {
                    expected,
                    actual: shape.kind,
                });
            }
            assert_eq!(words[0], shape.logical_len as u64);
            Ok(*shape)
        }
    }

    #[test]
    fn bounded_export_copies_shared_external_payloads_once_and_restores_on_refusal() {
        let array = Arc::new(
            ObjectDescriptor::external(ExternalStorageKind::BoxedArray, &testing::target())
                .unwrap(),
        );
        let bytes = Arc::new(
            ObjectDescriptor::external(ExternalStorageKind::Bytes, &testing::target()).unwrap(),
        );
        let descriptors = vec![Arc::clone(&array), Arc::clone(&bytes)];
        let children = 4200;
        let capacity = (children + 1) * 16;
        let mut space = DescriptorSpace::new(descriptors.iter().cloned()).unwrap();
        let mut source = DescriptorArena::reserve(capacity, &mut space).unwrap();
        let base = source.destination().unwrap().as_mut_ptr();
        let mut slots = vec![2 * children as u64];
        for child in 0..children {
            let word = (base as usize + (child + 1) * 16) | usize::from(bytes.tag());
            slots.extend([word as u64, word as u64]);
        }
        let mut exporter = CountingPayloads {
            payloads: vec![(
                PayloadShape {
                    kind: ExternalStorageKind::BoxedArray,
                    logical_len: 2 * children,
                    align: 8,
                },
                slots.into_boxed_slice(),
            )],
            calls: Cell::new(0),
        };
        for child in 0..children {
            exporter.payloads.push((
                PayloadShape {
                    kind: ExternalStorageKind::Bytes,
                    logical_len: 1,
                    align: 8,
                },
                vec![1, child as u64 % 256].into_boxed_slice(),
            ));
        }
        let mut layout = ExportLayout::default();
        layout
            .include(base as usize, &array, DescriptorState::Live)
            .unwrap();
        // All fixture storage is exclusively owned, initialized and pinned
        // before export; sealing proves each external wrapper's exact start.
        unsafe {
            array.initialize_header(base);
            array
                .external_payload_slot(base, 16)
                .unwrap()
                .write(exporter.payloads[0].1.as_ptr().cast_mut().cast());
            for child in 0..children {
                let object = base.add((child + 1) * 16);
                layout
                    .include(object as usize, &bytes, DescriptorState::Live)
                    .unwrap();
                bytes.initialize_header(object);
                bytes
                    .external_payload_slot(object, 16)
                    .unwrap()
                    .write(exporter.payloads[child + 1].1.as_ptr().cast_mut().cast());
            }
        }
        source.seal(capacity, &mut space).unwrap();
        let source_before =
            unsafe { std::slice::from_raw_parts(base.cast::<u64>(), capacity / 8) }.to_vec();
        let payload_before = exporter.payloads[0].1.to_vec();
        let roots = [base as usize | usize::from(array.tag()); 2];
        assert!(matches!(
            unsafe {
                export_reachable(
                    &roots,
                    ExportLayout {
                        bytes: 16,
                        ..layout
                    },
                    &source,
                    &mut space,
                    &exporter,
                )
            },
            Err(DescriptorTraceError::InsufficientSpace { .. })
        ));
        assert_eq!(
            unsafe { std::slice::from_raw_parts(base.cast::<u64>(), capacity / 8) },
            source_before.as_slice()
        );
        assert_eq!(exporter.payloads[0].1.as_ref(), payload_before.as_slice());
        exporter.calls.set(0);
        let parcel =
            unsafe { export_reachable(&roots, layout, &source, &mut space, &exporter) }.unwrap();
        assert!(capacity > 64 * 1024);
        assert_eq!(parcel.bytes(), capacity);
        assert_eq!(parcel.roots()[0], parcel.roots()[1]);
        assert_eq!(parcel.payloads().len(), children + 1);
        assert_eq!(
            exporter.calls.get(),
            children + 1,
            "one copy phase, one copy per published identity"
        );
        assert_eq!(
            unsafe { std::slice::from_raw_parts(base.cast::<u64>(), capacity / 8) },
            source_before.as_slice()
        );
        assert_eq!(exporter.payloads[0].1.as_ref(), payload_before.as_slice());
    }
}
