//! Invocation-local descriptor retention uses the old-space lifetime.
//! Prepared GC and observation borrow their exact-start admission owner. The
//! invocation boxes this owner, clears the machine-state borrow at teardown,
//! and remains !Send so compiled-code custody stays on its owning thread.
//! The host operation reports each returned error through runtime_error.
//! Writing it to the generated call's pending outcome here would make a
//! refused host reservation outlive its operation.

use crate::{
    context::VMContext,
    host_fns::{RetentionPromotionDiagnostic, RuntimeError},
    machine_state::{GcRootBoundaries, MachineState, RetiringPayloads},
};
use std::collections::HashMap;
use std::rc::Rc;
use tidepool_heap::{
    descriptor_region::{
        DescriptorArena, DescriptorOldSpace, DescriptorSourceSpace, StableReference,
    },
    execution_descriptor::{DescriptorTraceError, ObjectDescriptor},
    external_storage::{ExternalPayloadOwner, ExternalStorageValidationError},
    gc::{
        promotion::{
            compact_descriptor_arenas, promote_and_fixup, PromotionDiagnostic, PromotionFailure,
        },
        raw::CopyEdge,
    },
    managed_reference::untag,
};

fn promotion_error(
    error: PromotionFailure,
    roots: &[*mut *mut u8],
    classes: &GcRootBoundaries,
) -> RuntimeError {
    let promotion = match error {
        PromotionFailure::Preparation(cause) => return preparation_error(cause),
        PromotionFailure::Incomplete(promotion) => promotion,
    };
    let root_classes = match promotion.origin.map(|origin| origin.edge) {
        Some(CopyEdge::Root { slot, .. }) => Some(classes.classify(roots, slot)),
        _ => None,
    };
    RuntimeError::IncompletePromotion(RetentionPromotionDiagnostic {
        promotion,
        root_classes,
    })
}

fn post_copy_failure(cause: DescriptorTraceError) -> RuntimeError {
    RuntimeError::IncompletePromotion(RetentionPromotionDiagnostic {
        promotion: PromotionDiagnostic::post_copy(cause),
        root_classes: None,
    })
}

/// Only a newly appended destination can still be sealed by a copier.
/// Frozen arenas can have forwarding headers, but their extents never change.
#[derive(Default)]
pub(crate) struct PreparedArenas {
    arenas: Vec<DescriptorArena>,
    /// Sum of sealed extents excluding the tail, which is read directly.
    frozen_bytes: usize,
    /// The whole destination remains allocated even if few objects survive.
    reserved_bytes: usize,
    #[cfg(test)]
    pub(crate) fail_reservation: Option<super::CopyReservation>,
}

impl std::ops::Deref for PreparedArenas {
    type Target = [DescriptorArena];

    fn deref(&self) -> &Self::Target {
        &self.arenas
    }
}

impl PreparedArenas {
    pub(super) fn bytes_used(&self) -> usize {
        self.frozen_bytes + self.last().map_or(0, DescriptorArena::bytes_used)
    }

    pub(crate) fn reserved_bytes(&self) -> usize {
        self.reserved_bytes
    }

    pub(crate) fn reserve_destination(&mut self) -> Result<(), RuntimeError> {
        #[cfg(test)]
        let count = if self.fail_reservation == Some(super::CopyReservation::Destination) {
            self.fail_reservation = None;
            usize::MAX
        } else {
            1
        };
        #[cfg(not(test))]
        let count = 1;
        self.arenas
            .try_reserve(count)
            .map_err(|_| RuntimeError::HeapOverflow)
    }

    pub(crate) fn push(&mut self, arena: DescriptorArena) {
        let frozen_bytes = self.bytes_used();
        self.reserved_bytes += arena.allocation_range().len();
        self.arenas.push(arena);
        self.frozen_bytes = frozen_bytes;
    }

    fn begin_copy(
        &mut self,
        destination: DescriptorArena,
    ) -> (FrozenArenas<'_>, &mut DescriptorArena) {
        self.push(destination);
        let (tail, sources) = self
            .arenas
            .split_last_mut()
            .expect("destination just appended");
        let frozen = FrozenArenas {
            arenas: sources,
            bytes: self.frozen_bytes,
        };
        (frozen, tail)
    }

    pub(crate) fn pop(&mut self) -> Option<DescriptorArena> {
        let arena = self.arenas.pop()?;
        self.reserved_bytes -= arena.allocation_range().len();
        self.frozen_bytes -= self.last().map_or(0, DescriptorArena::bytes_used);
        Some(arena)
    }

    fn retire_tail(&mut self, machine: &MachineState) {
        let tail = self.pop().expect("registered compaction arena");
        let range = tail.allocation_range();
        machine.retire_old_space_arena(range.start as *const u8, range.end as *const u8);
    }

    fn finish_compaction(&mut self) {
        self.arenas.drain(..self.arenas.len() - 1);
        self.frozen_bytes = 0;
        self.reserved_bytes = self.arenas[0].allocation_range().len();
    }
}

// SAFETY: prepared arenas are owned by this OldSpace and remain allocated for
// the invocation lifetime. Ordinary prepared collection and observation only
// borrow this owner while no promotion mutates the arena vector.
unsafe impl DescriptorOldSpace for super::OldSpace {
    fn admit(&self, encoded: usize) -> Result<Option<StableReference>, DescriptorTraceError> {
        self.prepared_arenas.arenas.as_slice().admit(encoded)
    }
}

/// Arenas preceding a copy destination, including only their sealed bytes.
/// Compaction treats these as sources and recognizes forwarded objects.
/// Promotion admits the sealed slice as stable targets instead.
struct FrozenArenas<'a> {
    arenas: &'a [DescriptorArena],
    bytes: usize,
}

impl FrozenArenas<'_> {
    /// Whether `encoded` names storage inside the retiring arenas at all.
    /// Used to select which nursery fields are compaction roots; exactness is
    /// proven by the copier's own admission, not here.
    fn references_source(&self, encoded: usize) -> bool {
        let address = untag(encoded);
        self.arenas
            .iter()
            .any(|arena| arena.allocation_range().contains(&address))
    }

    /// Record owner identities in the same pass that sizes copier scratch.
    fn payloads<'a>(
        &self,
        machine: &'a MachineState,
    ) -> Result<RetiringPayloads<'a>, DescriptorTraceError> {
        let mut payloads = RetiringPayloads::new(machine);
        for arena in self.arenas {
            arena.walk_sealed(|object, descriptor| {
                if let Some(kind) = descriptor.external_kind() {
                    // SAFETY: walk_sealed proves the extent of this exact
                    // wrapper. The ledger validates the payload before use.
                    let address = unsafe {
                        descriptor
                            .external_payload_slot(object, descriptor.allocation_extent() as usize)?
                            .read()
                    };
                    payloads
                        .source(address, kind)
                        .map_err(DescriptorTraceError::ExternalPayload)?;
                }
                Ok(())
            })?;
        }
        Ok(payloads)
    }
}

// SAFETY: the copier exclusively borrows the owning OldSpace. The frozen
// slice excludes the destination, and its sealed starts and extents remain
// valid at fixed addresses until the copy finishes.
unsafe impl DescriptorSourceSpace for FrozenArenas<'_> {
    fn locate_start(&self, address: usize) -> Result<Option<usize>, DescriptorTraceError> {
        for arena in self.arenas {
            if let Some(available) = arena.locate_start(address)? {
                return Ok(Some(available));
            }
        }
        Ok(None)
    }

    fn covers_slot(&self, address: usize) -> bool {
        self.arenas.iter().any(|arena| {
            let range = arena.allocation_range();
            let end = address.saturating_add(std::mem::size_of::<*mut u8>());
            address < range.end && range.start < end
        })
    }

    fn overlaps_range(&self, start: usize, end: usize) -> bool {
        self.arenas.iter().any(|arena| {
            let range = arena.allocation_range();
            start < range.end && range.start < end
        })
    }

    fn source_bytes(&self) -> usize {
        self.bytes
    }
}

/// The live nursery as seen by a compaction: what stays put while old space
/// moves. Every exact object start found by the pre-copy walk, with the
/// descriptor that walk proved, so admission can validate state and tag the
/// way an arena does.
struct NurseryObjects {
    start: usize,
    end: usize,
    /// Descriptors are pinned by the machine's installed descriptor space,
    /// which the copy borrows mutably only for its scratch; no descriptor is
    /// added or removed while this view exists.
    objects: HashMap<usize, *const ObjectDescriptor>,
}

// SAFETY: the walk that built `objects` proved every start and its descriptor
// against the machine's installed descriptor space, and no mutator runs
// between that walk and the end of the copy that borrows this view.
unsafe impl DescriptorOldSpace for NurseryObjects {
    fn admit(&self, encoded: usize) -> Result<Option<StableReference>, DescriptorTraceError> {
        let address = untag(encoded);
        if address < self.start || address >= self.end {
            return Ok(None);
        }
        let descriptor = self
            .objects
            .get(&address)
            .ok_or(DescriptorTraceError::InvalidManagedPointer { address })?;
        // SAFETY: pinned for the view's life (see `objects`).
        let descriptor = unsafe { &**descriptor };
        // SAFETY: an exact start proven by the pre-copy walk, readable to the
        // end of the live nursery prefix.
        let state = unsafe { descriptor.state(address as *const u8, self.end - address) }?;
        StableReference::checked(encoded, descriptor, state).map(Some)
    }
}

/// What one prepared-arena compaction reclaimed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct PreparedCompactionStats {
    pub before_bytes: usize,
    pub after_bytes: usize,
    pub reclaimed_bytes: usize,
}

impl super::OldSpace {
    /// Compact every prepared arena into one fresh arena holding exactly the
    /// live descriptor objects.
    ///
    /// This is the promotion copy with its source generalized: the retiring
    /// arenas replace the nursery range, and the NURSERY becomes the admitted
    /// stable space. The machine snapshot already contains all installed
    /// program roots. Only the nursery edges into old space need joining
    /// here. A remembered slot inside a retiring arena is not a root: it
    /// travels with its object and is re-registered at the copied address.
    /// External slots belonging to these arenas also travel through their
    /// wrappers. The nursery walk contributes any independently held aliases.
    ///
    /// # Safety
    /// No generated frame is live, no temporary root is registered and no
    /// observation borrows old space (the caller holds `Quiescent`).
    /// `machine`, `vmctx` and this OldSpace belong to one invocation, and
    /// every owner stays installed through the copy.
    pub(crate) unsafe fn compact_prepared(
        &mut self,
        machine: &MachineState,
        vmctx: &mut VMContext,
    ) -> Result<PreparedCompactionStats, RuntimeError> {
        let before_bytes = self.prepared_bytes_used();
        if self.prepared_arenas.is_empty() {
            return Ok(PreparedCompactionStats::default());
        }
        if before_bytes == 0 {
            // Empty arenas hold no object any slot could name.
            while !self.prepared_arenas.is_empty() {
                self.prepared_arenas.retire_tail(machine);
            }
            return Ok(PreparedCompactionStats::default());
        }
        if machine.prepared_call_status() != crate::prepared_control::CallStatus::Success {
            return Err(machine
                .current_failure()
                .map_or(crate::host_fns::bad_pointer(), |failure| failure.cause));
        }
        let mut state = machine
            .take_gc_state()
            .ok_or_else(|| crate::host_fns::bad_pointer())?;
        // Always restore the owning GcState, including terminal failure: a
        // partially forwarded source still holds live pointers.
        let outcome: Result<PreparedCompactionStats, RuntimeError> = (|| {
            let source = FrozenArenas {
                arenas: &self.prepared_arenas,
                bytes: before_bytes,
            };
            let mut payloads = source.payloads(machine).map_err(preparation_error)?;
            let (snapshot, classes) = payloads.roots().into_classified_slots();
            let used = (vmctx.alloc_ptr as usize)
                .checked_sub(state.active_start as usize)
                .filter(|used| *used <= state.active_size && used % 8 == 0)
                .ok_or_else(|| crate::host_fns::bad_pointer())?;
            let prepared = state
                .prepared
                .as_mut()
                .ok_or_else(|| crate::host_fns::bad_pointer())?;

            // Every fallible step precedes the first forwarded header.
            let mut roots = Vec::new();
            roots
                .try_reserve(snapshot.len())
                .map_err(|_| RuntimeError::HeapOverflow)?;
            let nursery = {
                roots.extend(
                    snapshot
                        .iter()
                        .copied()
                        .filter(|&slot| !source.covers_slot(slot as usize)),
                );
                scan_nursery_edges(
                    &prepared.space,
                    machine,
                    state.active_start,
                    used,
                    &source,
                    &mut payloads,
                    &mut roots,
                )?
            };
            let retiring_ranges: Vec<(*const u8, *const u8)> = {
                let mut ranges = Vec::new();
                ranges
                    .try_reserve_exact(self.prepared_arenas.len())
                    .map_err(|_| RuntimeError::HeapOverflow)?;
                ranges.extend(self.prepared_arenas.iter().map(|arena| {
                    let range = arena.allocation_range();
                    (range.start as *const u8, range.end as *const u8)
                }));
                ranges
            };
            let arena = DescriptorArena::reserve(before_bytes, &mut prepared.space)
                .map_err(preparation_error)?;
            self.prepared_arenas.reserve_destination()?;
            // Register before the first possible forward. Only preparation
            // refusal proves the destination is still unreferenced.
            let range = arena.allocation_range();
            machine.register_old_space_arena(range.start as *const u8, range.end as *const u8);
            machine.arm_write_barrier();
            let external_handles = payloads.wrapper_count();
            // Exercise the copier's real fallible reserve after registration
            // without exhausting the process allocator.
            #[cfg(test)]
            let external_handles = match self.prepared_arenas.fail_reservation.take() {
                Some(super::CopyReservation::CompactionScratch) => usize::MAX,
                _ => external_handles,
            };
            let (retiring, destination) = self.prepared_arenas.begin_copy(arena);
            let copied = compact_descriptor_arenas(
                &roots,
                &retiring,
                external_handles,
                destination,
                &mut prepared.space,
                Some(&nursery),
                machine,
            )
            .map_err(|error| {
                if matches!(error, PromotionFailure::Preparation(_)) {
                    self.prepared_arenas.retire_tail(machine);
                }
                promotion_error(error, &snapshot, &classes)
            })?;

            // The copy succeeded: the retiring arenas hold only forwarding
            // headers, so nothing below may leave them installed.
            payloads.commit(copied.external_payloads());
            for (start, end) in retiring_ranges {
                machine.retire_old_space_arena(start, end);
            }
            machine.bump_gc_generation();
            self.prepared_arenas.finish_compaction();
            if copied.bytes_copied == 0 {
                // Nothing is live in old space: keep no empty arena either.
                self.prepared_arenas.retire_tail(machine);
                return Ok(PreparedCompactionStats {
                    before_bytes,
                    after_bytes: 0,
                    reclaimed_bytes: before_bytes,
                });
            }
            // Re-register the old-to-young edges at their copied addresses.
            // External owners kept by the copy already provide their slots.
            self.prepared_arenas[0]
                .walk_sealed(|object, descriptor| {
                    if descriptor.external_kind().is_some() {
                        return Ok(());
                    }
                    let extent = descriptor.allocation_extent() as usize;
                    descriptor.for_each_trace_slot(object, extent, |slot| {
                        let value = untag(std::ptr::read(slot) as usize);
                        if value >= nursery.start && value < nursery.end {
                            machine.register_remembered_slot(slot);
                        }
                    })
                })
                .map_err(post_copy_failure)?;
            let after_bytes = copied.bytes_copied;
            Ok(PreparedCompactionStats {
                before_bytes,
                after_bytes,
                reclaimed_bytes: before_bytes.saturating_sub(after_bytes),
            })
        })();
        machine.put_gc_state(state);
        outcome
    }

    /// Promote selected prepared roots and give each one a stable,
    /// persistently registered cell transferred into its ledger owner.
    ///
    /// The returned slots are the only representation a handle ledger may
    /// retain.  Callers must never retain the temporary result/argument slot:
    /// that storage belongs to one execution frame and is removed at unwind.
    pub(crate) unsafe fn retain_prepared(
        &mut self,
        machine: &Rc<MachineState>,
        vmctx: &mut VMContext,
        selected: &[*mut *mut u8],
    ) -> Result<Vec<super::OwnedRootCell>, RuntimeError> {
        // Every fallible bookkeeping step is completed before promotion
        // mutates the nursery.  After promotion only infallible ownership
        // publication remains, so a multi-result transfer is all-or-nothing
        // from the caller's perspective.
        let mut retained = Vec::new();
        retained
            .try_reserve_exact(selected.len())
            .map_err(|_| RuntimeError::HeapOverflow)?;
        machine.try_reserve_persistent_roots(selected.len())?;
        for &source in selected {
            if source.is_null() || (*source).is_null() {
                return Err(crate::host_fns::bad_pointer());
            }
        }
        for &source in selected {
            retained.push(super::OwnedRootCell::new(machine, *source)?);
        }
        // New cells are complete registered physical roots before promotion;
        // the copier updates them together with the selected temporary slots.
        // Original invocation/code owners remain admitted throughout this span.
        // No native call, callback or program-liveness collection runs until
        // the caller publishes the cells into the ledger. Physical registration
        // alone would not retain program code. Refusal drops candidate owners.
        self.promote_prepared(machine, vmctx, selected)?;
        Ok(retained)
    }

    /// # Safety
    /// No generated frames are live. Selected slots belong to the complete
    /// invocation root registry; vmctx/machine/OldSpace belong to that same
    /// invocation. Every owner remains installed through both copying phases.
    pub(crate) unsafe fn promote_prepared(
        &mut self,
        machine: &MachineState,
        vmctx: &mut VMContext,
        selected: &[*mut *mut u8],
    ) -> Result<(), RuntimeError> {
        if machine.prepared_call_status() != crate::prepared_control::CallStatus::Success {
            return Err(machine
                .current_failure()
                .map_or(crate::host_fns::bad_pointer(), |failure| failure.cause));
        }
        let (active_start, active_size) = machine
            .gc_active_range()
            .ok_or_else(|| crate::host_fns::bad_pointer())?;
        let active_end = (active_start as usize)
            .checked_add(active_size)
            .ok_or_else(|| crate::host_fns::bad_pointer())?;
        // Static and previously retained results already have stable owners;
        // retention promotion is a no-op for them and must not manufacture an
        // empty descriptor arena.
        let mut already_stable = true;
        for &slot in selected {
            let encoded = *slot as usize;
            let address = tidepool_heap::managed_reference::untag(encoded);
            if address >= active_start as usize && address < active_end {
                already_stable = false;
                continue;
            }
            if self.admit(encoded).map_err(preparation_error)?.is_some()
                || machine
                    .prepared_static_reference(encoded)
                    .map_err(preparation_error)?
                    .is_some()
            {
                continue;
            }
            return Err(preparation_error(
                DescriptorTraceError::InvalidManagedPointer { address },
            ));
        }
        if already_stable {
            return Ok(());
        }
        let (roots, classes) = machine.complete_root_snapshot(&[]).into_classified_slots();
        let mut state = machine
            .take_gc_state()
            .ok_or_else(|| crate::host_fns::bad_pointer())?;
        // Always restore the owning GcState, including terminal failure. Its
        // semispaces may both contain live pointers after partial forwarding.
        let outcome: Result<(), RuntimeError> = (|| {
            let used = (vmctx.alloc_ptr as usize)
                .checked_sub(state.active_start as usize)
                .filter(|used| *used <= state.active_size && used % 8 == 0)
                .ok_or_else(|| crate::host_fns::bad_pointer())?;
            let active = state
                .active_buffer
                .as_mut()
                .ok_or_else(|| crate::host_fns::bad_pointer())?;
            let prepared = state
                .prepared
                .as_mut()
                .ok_or_else(|| crate::host_fns::bad_pointer())?;
            if prepared.spare.len() < active.len() {
                prepared
                    .spare
                    .try_reserve_exact(active.len() - prepared.spare.len())
                    .map_err(|_| RuntimeError::HeapOverflow)?;
                prepared.spare.resize(active.len(), 0);
            }
            self.prepared_arenas.reserve_destination()?;
            let spare = std::slice::from_raw_parts_mut(
                prepared.spare.as_mut_ptr().cast::<u8>(),
                prepared.spare.len() * 8,
            );
            let arenas = &mut self.prepared_arenas;
            let empty = &mut None;
            let copied = promote_and_fixup(
                selected,
                &roots,
                state.active_start,
                used,
                spare,
                &mut prepared.space,
                machine,
                move |arena| {
                    let range = arena.allocation_range();
                    // Updated roots may all resolve to old or static targets.
                    // No address in an empty destination can escape fixup.
                    if range.is_empty() {
                        return (&arenas[..], empty.insert(arena));
                    }
                    machine
                        .register_old_space_arena(range.start as *const u8, range.end as *const u8);
                    machine.arm_write_barrier();
                    let (previous, destination) = arenas.begin_copy(arena);
                    (previous.arenas, destination)
                },
            )
            .map_err(|error| promotion_error(error, &roots, &classes))?;
            // Publish the consistent nursery before retention bookkeeping.
            // Any subsequent bookkeeping failure is terminal and preserves
            // every heap/payload owner through unwind.
            std::mem::swap(active, &mut prepared.spare);
            state.active_start = active.as_mut_ptr().cast();
            state.active_size = active.len() * 8;
            prepared.used = copied.nursery_bytes;
            vmctx.alloc_ptr = state.active_start.add(copied.nursery_bytes);
            vmctx.alloc_limit = state.active_start.add(state.active_size);
            machine.bump_gc_generation();
            machine
                .retain_external_payloads(&copied.promoted_external_payloads)
                .map_err(|error| post_copy_failure(DescriptorTraceError::ExternalPayload(error)))?;
            Ok(())
        })();
        machine.put_gc_state(state);
        outcome
    }
}

/// Walk the live nursery prefix by exact starts (the walk the ordinary
/// collector's preparation performs), recording each object for admission and
/// appending every reference or external-payload slot that currently names
/// retiring old space to `roots`. Nothing is mutated.
///
/// # Safety
/// `start..start+used` is the machine's initialized live nursery prefix and
/// `space` its installed descriptor space.
unsafe fn scan_nursery_edges(
    space: &tidepool_heap::gc::raw::DescriptorSpace,
    external: &dyn ExternalPayloadOwner,
    start: *mut u8,
    used: usize,
    source: &FrozenArenas<'_>,
    payloads: &mut RetiringPayloads<'_>,
    roots: &mut Vec<*mut *mut u8>,
) -> Result<NurseryObjects, RuntimeError> {
    let base = start as usize;
    let end = base
        .checked_add(used)
        .ok_or_else(|| crate::host_fns::bad_pointer())?;
    let mut objects = HashMap::new();
    let mut offset = 0;
    while offset < used {
        let object = start.add(offset);
        let identity = object.cast::<usize>().read() & !7;
        let descriptor = space
            .live_descriptor(identity)
            .ok_or_else(|| crate::host_fns::bad_pointer())?;
        let extent = descriptor.allocation_extent() as usize;
        if extent < 16 || !extent.is_multiple_of(8) || extent > used - offset {
            return Err(crate::host_fns::bad_pointer());
        }
        if let Some(kind) = descriptor.external_kind() {
            let payload = descriptor
                .external_payload_slot(object, extent)
                .map_err(preparation_error)?
                .read();
            payloads.nursery_alias(payload);
            let slots = external
                .slots(payload, kind)
                .map_err(|error| preparation_error(DescriptorTraceError::ExternalPayload(error)))?;
            roots
                .try_reserve(slots.len())
                .map_err(|_| RuntimeError::HeapOverflow)?;
            for slot in slots {
                if source.references_source(slot.read() as usize) {
                    roots.push(slot);
                }
            }
        } else {
            let mut overflow = false;
            descriptor
                .for_each_trace_slot(object, extent, |slot| {
                    if source.references_source(slot.read() as usize) {
                        if roots.try_reserve(1).is_err() {
                            overflow = true;
                        } else {
                            roots.push(slot);
                        }
                    }
                })
                .map_err(preparation_error)?;
            if overflow {
                return Err(RuntimeError::HeapOverflow);
            }
        }
        objects
            .try_reserve(1)
            .map_err(|_| RuntimeError::HeapOverflow)?;
        objects.insert(object as usize, std::ptr::from_ref(descriptor));
        offset += extent;
    }
    Ok(NurseryObjects {
        start: base,
        end,
        objects,
    })
}

fn preparation_error(error: DescriptorTraceError) -> RuntimeError {
    match error {
        DescriptorTraceError::MetadataAllocation
        | DescriptorTraceError::ExternalPayload(
            ExternalStorageValidationError::BookkeepingAllocation,
        ) => RuntimeError::HeapOverflow,
        cause => RuntimeError::PromotionPreparation(cause),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;
    use std::sync::Arc;
    use tidepool_heap::execution_descriptor::DescriptorState;
    use tidepool_heap::external_storage::ExternalStorageKind;
    use tidepool_heap::gc::raw::DescriptorSpace;
    use tidepool_heap::managed_reference::tag_of;
    use tidepool_repr::execution_schema::{
        Architecture, Endianness, StorageLayout, TargetDescriptor,
    };

    #[test]
    fn sealed_bytes_follow_copy_destinations_and_rollback() {
        let target = tidepool_repr::execution_schema::testing::target();
        let layout = StorageLayout::for_reps(&target, &[]).unwrap();
        let leaf = Arc::new(ObjectDescriptor::constructor(1, layout, None).unwrap());
        let extent = leaf.allocation_extent() as usize;
        let mut space = DescriptorSpace::new([leaf.clone()]).unwrap();
        let reserve =
            |space: &mut DescriptorSpace| DescriptorArena::reserve(extent * 4, space).unwrap();
        let seal = |arena: &mut DescriptorArena, count, space: &mut DescriptorSpace| {
            for object in arena
                .destination()
                .unwrap()
                .chunks_exact_mut(extent)
                .take(count)
            {
                // SAFETY: one complete, otherwise empty leaf per chunk.
                unsafe { leaf.initialize_header(object.as_mut_ptr()) };
            }
            arena.seal(extent * count, space).unwrap();
        };
        let check = |arenas: &PreparedArenas, count| {
            let sealed = arenas
                .iter()
                .map(DescriptorArena::bytes_used)
                .sum::<usize>();
            assert_eq!(sealed, count * extent);
            assert_eq!(arenas.bytes_used(), sealed);
            assert_eq!(
                arenas.reserved_bytes(),
                arenas
                    .iter()
                    .map(|arena| arena.allocation_range().len())
                    .sum::<usize>()
            );
        };
        let mut arenas = PreparedArenas::default();
        check(&arenas, 0);
        for n in [1, 2] {
            let (_, tail) = arenas.begin_copy(reserve(&mut space));
            seal(tail, n, &mut space);
        }
        check(&arenas, 3);

        // Imports arrive pre-sealed. Refusal restores the previous tail.
        let mut parcel = reserve(&mut space);
        seal(&mut parcel, 4, &mut space);
        arenas.push(parcel);
        check(&arenas, 7);
        arenas.pop().unwrap();
        check(&arenas, 3);

        // A failed copy can leave an owned, unsealed destination.
        let (_, tail) = arenas.begin_copy(reserve(&mut space));
        assert!(tail.seal(5 * extent, &mut space).is_err());
        check(&arenas, 3);
        let (retiring, tail) = arenas.begin_copy(reserve(&mut space));
        seal(tail, 2, &mut space);
        assert_eq!(retiring.source_bytes(), 3 * extent);
        check(&arenas, 5);
        arenas.finish_compaction();
        check(&arenas, 2);
        arenas.pop().unwrap();
        check(&arenas, 0);
    }

    #[test]
    fn copy_bookkeeping_allocation_is_reusable_only_before_forwarding() {
        for cause in [
            DescriptorTraceError::MetadataAllocation,
            DescriptorTraceError::ExternalPayload(
                ExternalStorageValidationError::BookkeepingAllocation,
            ),
        ] {
            assert_eq!(preparation_error(cause.clone()), RuntimeError::HeapOverflow);
            let incomplete = post_copy_failure(cause);
            assert_eq!(
                incomplete.machine_disposition(),
                crate::machine_state::MachineDisposition::Unavailable
            );
        }
    }

    #[test]
    fn promotion_preparation_preserves_the_external_owner_refusal_before_forwarding() {
        let target = tidepool_repr::execution_schema::testing::target();
        let wrapper =
            Arc::new(ObjectDescriptor::external(ExternalStorageKind::BoxedArray, &target).unwrap());
        let machine = MachineState::new();
        machine
            .install_prepared_buffer(vec![0; 64], vec![wrapper.clone()])
            .unwrap();
        let payload = machine
            .allocate_external_storage(ExternalStorageKind::Bytes, 4)
            .unwrap();
        assert!(machine
            .slots(payload, ExternalStorageKind::Bytes)
            .unwrap()
            .is_empty());
        let (start, size) = machine.gc_active_range().unwrap();
        let mut vmctx = unsafe { VMContext::new(start, start.add(size)) };
        vmctx.machine_state = &machine as *const _ as *mut _;
        let extent = wrapper.allocation_extent() as usize;
        assert!(extent <= size);
        // Deliberately bind a valid byte payload to a boxed-array wrapper.
        unsafe {
            wrapper.initialize_header(start);
            wrapper
                .external_payload_slot(start, extent)
                .unwrap()
                .write(payload);
            vmctx.alloc_ptr = start.add(extent);
        }
        let mut old = super::super::OldSpace::new();
        let mut root = start;
        machine.register_rust_root(&mut root);
        let refusal =
            unsafe { old.promote_prepared(&machine, &mut vmctx, &[&mut root]) }.unwrap_err();
        assert_eq!(
            refusal,
            RuntimeError::PromotionPreparation(DescriptorTraceError::ExternalPayload(
                ExternalStorageValidationError::KindMismatch {
                    expected: ExternalStorageKind::BoxedArray,
                    actual: ExternalStorageKind::Bytes,
                }
            ))
        );
        assert_eq!(
            refusal.machine_disposition(),
            crate::machine_state::MachineDisposition::Unavailable
        );
        assert_eq!(root, start);
        assert_eq!(
            unsafe { wrapper.state(start, extent) }.unwrap(),
            DescriptorState::Live
        );
        assert!(old.prepared_arenas.is_empty());
        assert!(machine.old_space_arena_ranges().is_empty());
        machine.truncate_rust_roots(0);
    }

    #[test]
    fn updated_roots_reaching_old_and_static_targets_add_no_arenas() {
        use tidepool_heap::execution_descriptor::ObjectKind;
        use tidepool_heap::static_region::StaticImage;
        use tidepool_repr::execution_schema::ValueId;

        let target = tidepool_repr::execution_schema::testing::target();
        let layout = StorageLayout::for_reps(&target, &[]).unwrap();
        let leaf = Arc::new(ObjectDescriptor::constructor(1, layout.clone(), None).unwrap());
        let thunk = Arc::new(ObjectDescriptor::new(ObjectKind::Thunk, layout, None).unwrap());
        let extent = leaf.allocation_extent() as usize;
        let mut words = vec![0; extent / 8];
        words[0] = leaf.initial_header_word() as u64;
        let image =
            StaticImage::new(words, vec![], [(ValueId(0), 0)].into(), [leaf.clone()]).unwrap();
        let region = Arc::new(image.instantiate().unwrap());
        let static_target = region.entry(ValueId(0)).unwrap() as *mut u8;
        let machine = MachineState::new();
        machine
            .install_prepared_buffer_with_static_region(
                vec![0; 64],
                vec![leaf.clone(), thunk.clone()],
                Some(region),
            )
            .unwrap();
        let (start, size) = machine.gc_active_range().unwrap();
        let mut vmctx = unsafe { VMContext::new(start, start.add(size)) };
        vmctx.machine_state = &machine as *const _ as *mut _;
        let mut old = super::super::OldSpace::new();
        let mut root = (start as usize | usize::from(leaf.tag())) as *mut u8;
        machine.try_reserve_persistent_roots(3).unwrap();
        machine.register_persistent_root(&mut root);
        unsafe {
            leaf.initialize_header(start);
            vmctx.alloc_ptr = start.add(extent);
            old.promote_prepared(&machine, &mut vmctx, &[&mut root])
                .unwrap();
        }
        let registered = machine.old_space_arena_ranges();
        assert_eq!(registered.len(), 1);
        let mut roots = [root, static_target];
        let slots = roots.each_mut().map(std::ptr::from_mut);
        for slot in slots {
            machine.register_persistent_root(slot);
        }
        // More than a full collection interval of zero-byte promotions.
        for _ in 0..40 {
            let (start, size) = machine.gc_active_range().unwrap();
            assert_eq!(vmctx.alloc_ptr, start);
            assert!(2 * thunk.allocation_extent() as usize <= size);
            unsafe {
                for (slot, target) in slots.into_iter().zip([root, static_target]) {
                    let object = vmctx.alloc_ptr;
                    object
                        .cast::<usize>()
                        .write(thunk.initial_header_word() | DescriptorState::Updated as usize);
                    object.add(8).cast::<*mut u8>().write(target);
                    vmctx.alloc_ptr = object.add(thunk.allocation_extent() as usize);
                    slot.write(object);
                }
                old.promote_prepared(&machine, &mut vmctx, &slots).unwrap();
            }
            assert_eq!(roots, [root, static_target]);
            assert_eq!(old.prepared_arenas.len(), 1);
            assert_eq!(old.prepared_arenas.reserved_bytes(), extent);
            assert_eq!(machine.old_space_arena_ranges(), registered);
        }
        let compacted = unsafe { old.compact_prepared(&machine, &mut vmctx) }.unwrap();
        assert_eq!(compacted.after_bytes, extent);
        assert_eq!(roots, [root, static_target]);
        machine.clear_persistent_roots();
    }

    fn compact_shared_payload(nursery_alias: bool) {
        let target = TargetDescriptor {
            architecture: Architecture::X86_64,
            endianness: Endianness::Little,
            pointer_width: 64,
            word_width: 64,
            abi: "sysv64".into(),
            features: Vec::new(),
        };
        let wrapper =
            Arc::new(ObjectDescriptor::external(ExternalStorageKind::BoxedArray, &target).unwrap());
        let descriptors = [wrapper.clone()];
        let machine = MachineState::new();
        machine
            .install_prepared_buffer(vec![0_u64; 64], descriptors.to_vec())
            .unwrap();
        let (start, size) = machine.gc_active_range().unwrap();
        let extent = wrapper.allocation_extent() as usize;
        let payload = machine
            .allocate_external_storage(ExternalStorageKind::BoxedArray, 1)
            .unwrap();
        let init = |address| unsafe {
            wrapper.initialize_header(address);
            wrapper
                .external_payload_slot(address, extent)
                .unwrap()
                .write(payload);
        };
        init(start);
        let mut root = start;
        machine.register_rust_root(&mut root);
        let mut vmctx = unsafe { VMContext::new(start, start.add(size)) };
        vmctx.machine_state = &machine as *const _ as *mut _;
        vmctx.alloc_ptr = unsafe { start.add(extent) };
        let mut old = super::super::OldSpace::new();
        unsafe { old.promote_prepared(&machine, &mut vmctx, &[&mut root]) }.unwrap();
        assert_eq!(machine.remembered_slots_count(), 1);
        let slot = payload.wrapping_add(8).cast::<*mut u8>();
        machine.store_external_element(payload, 0, root).unwrap();
        let copied = unsafe { old.compact_prepared(&machine, &mut vmctx) }.unwrap();
        assert_eq!(copied.after_bytes, extent);
        assert_eq!(
            unsafe { slot.read() },
            root,
            "the live cycle follows the copy"
        );
        if nursery_alias {
            machine
                .store_external_element(payload, 0, std::ptr::null_mut())
                .unwrap();
            root = vmctx.alloc_ptr;
            init(root);
            vmctx.alloc_ptr = unsafe { root.add(extent) };
        } else {
            machine.truncate_rust_roots(0);
        }
        let copied = unsafe { old.compact_prepared(&machine, &mut vmctx) }.unwrap();
        assert_eq!(
            copied.after_bytes, 0,
            "an array's own element is not its owner"
        );
        assert_eq!(machine.remembered_slots_count(), 0);
        assert_eq!(
            machine.external_storage_stats().live_objects,
            usize::from(nursery_alias)
        );
        if nursery_alias {
            machine
                .external_active_view(payload, ExternalStorageKind::BoxedArray)
                .expect("nursery alias remains readable");
            machine.truncate_rust_roots(0);
            machine
                .commit_external_sweep(machine.plan_external_minor_sweep(&HashSet::new()).unwrap())
                .unwrap();
            assert_eq!(
                machine.external_storage_stats().live_objects,
                0,
                "nursery owns the last alias"
            );
        }
        machine.clear_gc_state();
    }

    #[test]
    fn compaction_retires_an_unreachable_external_cycle() {
        compact_shared_payload(false);
    }

    #[test]
    fn compaction_returns_the_last_external_alias_to_nursery_ownership() {
        compact_shared_payload(true);
    }

    #[test]
    fn promotion_retains_external_payload_after_publishing_consistent_nursery() {
        let target = TargetDescriptor {
            architecture: Architecture::X86_64,
            endianness: Endianness::Little,
            pointer_width: 64,
            word_width: 64,
            abi: "sysv64".into(),
            features: Vec::new(),
        };
        let wrapper =
            Arc::new(ObjectDescriptor::external(ExternalStorageKind::BoxedArray, &target).unwrap());
        let leaf = Arc::new(
            ObjectDescriptor::constructor(1, StorageLayout::for_reps(&target, &[]).unwrap(), None)
                .unwrap(),
        );
        let used = wrapper.allocation_extent() as usize + leaf.allocation_extent() as usize;
        let machine = MachineState::new();
        machine
            .install_prepared_buffer(vec![0_u64; used / 8], vec![wrapper.clone(), leaf.clone()])
            .unwrap();
        let (start, size) = machine.gc_active_range().unwrap();
        let child = unsafe { start.add(wrapper.allocation_extent() as usize) };
        unsafe {
            wrapper.initialize_header(start);
            leaf.initialize_header(child);
        }
        let payload = machine
            .allocate_external_storage(ExternalStorageKind::BoxedArray, 1)
            .unwrap();
        machine
            .store_external_element(
                payload,
                0,
                (child as usize | usize::from(leaf.tag())) as *mut u8,
            )
            .unwrap();
        unsafe {
            wrapper
                .external_payload_slot(start, wrapper.allocation_extent() as usize)
                .unwrap()
                .write(payload);
        }
        let mut root = start;
        machine.register_rust_root(&mut root);
        let mut vmctx = unsafe { VMContext::new(start, start.add(size)) };
        vmctx.machine_state = &machine as *const _ as *mut _;
        vmctx.alloc_ptr = unsafe { start.add(used) };
        let mut old = super::super::OldSpace::new();
        unsafe { old.promote_prepared(&machine, &mut vmctx, &[&mut root]) }.unwrap();
        assert_eq!(machine.remembered_slots_count(), 1);
        machine
            .commit_external_sweep(machine.plan_external_minor_sweep(&HashSet::new()).unwrap())
            .unwrap();
        assert_eq!(machine.external_storage_stats().live_objects, 1);
        assert!(!root.is_null());
        machine.clear_gc_state();
    }

    /// Compaction over boxed-array edges in both directions: an old wrapper
    /// whose retained payload names a NURSERY child keeps that edge (and its
    /// remembered slot) untouched, while a nursery wrapper whose young
    /// payload names an OLD child has that slot rewritten to the copy. The
    /// unreachable old leaf is reclaimed and exactly one arena remains.
    #[test]
    fn compaction_follows_payload_edges_between_old_and_nursery() {
        let target = TargetDescriptor {
            architecture: Architecture::X86_64,
            endianness: Endianness::Little,
            pointer_width: 64,
            word_width: 64,
            abi: "sysv64".into(),
            features: Vec::new(),
        };
        let wrapper =
            Arc::new(ObjectDescriptor::external(ExternalStorageKind::BoxedArray, &target).unwrap());
        let leaf = Arc::new(
            ObjectDescriptor::constructor(1, StorageLayout::for_reps(&target, &[]).unwrap(), None)
                .unwrap(),
        );
        let descriptors = [wrapper.clone(), leaf.clone()];
        let w = wrapper.allocation_extent() as usize;
        let l = leaf.allocation_extent() as usize;
        let tagged = |object: *mut u8| (object as usize | usize::from(leaf.tag())) as *mut u8;
        let element = |payload: *mut u8| unsafe { payload.add(8).cast::<*mut u8>() };
        let machine = MachineState::new();
        machine
            .install_prepared_buffer(vec![0_u64; 64], descriptors.to_vec())
            .unwrap();
        let (start, size) = machine.gc_active_range().unwrap();

        // Old-bound graph: wrapper_o -> payload_o -> leaf_o, plus a leaf that
        // becomes garbage once promoted.
        let (leaf_o, leaf_g) = unsafe { (start.add(w), start.add(w + l)) };
        unsafe {
            wrapper.initialize_header(start);
            leaf.initialize_header(leaf_o);
            leaf.initialize_header(leaf_g);
        }
        let payload_o = machine
            .allocate_external_storage(ExternalStorageKind::BoxedArray, 1)
            .unwrap();
        machine
            .store_external_element(payload_o, 0, tagged(leaf_o))
            .unwrap();
        unsafe {
            wrapper
                .external_payload_slot(start, w)
                .unwrap()
                .write(payload_o);
        }
        let mut root_o = start;
        let mut root_g = tagged(leaf_g);
        machine.register_rust_root(&mut root_o);
        machine.register_rust_root(&mut root_g);
        let mut vmctx = unsafe { VMContext::new(start, start.add(size)) };
        vmctx.machine_state = &machine as *const _ as *mut _;
        vmctx.alloc_ptr = unsafe { start.add(w + 2 * l) };
        let mut old = super::super::OldSpace::new();
        unsafe { old.promote_prepared(&machine, &mut vmctx, &[&mut root_o, &mut root_g]) }.unwrap();
        assert_eq!(old.prepared_bytes_used(), w + 2 * l);
        root_g = std::ptr::null_mut();
        let promoted_leaf = unsafe { element(payload_o).read() };

        // Nursery graph: wrapper_n -> payload_n -> promoted leaf_o, and the
        // old payload now names a fresh nursery leaf.
        let cursor = vmctx.alloc_ptr;
        let (leaf_n, wrapper_n) = unsafe { (cursor, cursor.add(l)) };
        unsafe {
            leaf.initialize_header(leaf_n);
            wrapper.initialize_header(wrapper_n);
        }
        let payload_n = machine
            .allocate_external_storage(ExternalStorageKind::BoxedArray, 1)
            .unwrap();
        machine
            .store_external_element(payload_n, 0, promoted_leaf)
            .unwrap();
        unsafe {
            wrapper
                .external_payload_slot(wrapper_n, w)
                .unwrap()
                .write(payload_n);
        }
        machine
            .store_external_element(payload_o, 0, tagged(leaf_n))
            .unwrap();
        let mut root_n = wrapper_n;
        machine.register_rust_root(&mut root_n);
        vmctx.alloc_ptr = unsafe { cursor.add(l + w) };

        let stats =
            unsafe { old.compact_prepared(&machine, &mut vmctx) }.expect("compaction succeeds");
        assert_eq!(
            stats,
            PreparedCompactionStats {
                before_bytes: w + 2 * l,
                after_bytes: w + l,
                reclaimed_bytes: l,
            }
        );
        assert_eq!(old.prepared_arenas.len(), 1);
        let range = old.prepared_arenas[0].allocation_range();
        assert_eq!(
            machine.old_space_arena_ranges(),
            vec![(range.start as *const u8, range.end as *const u8)]
        );
        assert!(range.contains(&(root_o as usize)));
        assert_eq!(root_n, wrapper_n, "the nursery does not move");
        let copied_leaf = unsafe { element(payload_n).read() } as usize;
        assert!(range.contains(&untag(copied_leaf)));
        assert_ne!(copied_leaf, promoted_leaf as usize);
        assert_eq!(tag_of(copied_leaf), leaf.tag());
        assert_eq!(
            unsafe { leaf.state(untag(copied_leaf) as *const u8, l) }.unwrap(),
            DescriptorState::Live
        );
        assert_eq!(unsafe { element(payload_o).read() }, tagged(leaf_n));
        assert!(machine
            .remembered_slots_snapshot()
            .contains(&element(payload_o)));
        assert!(root_g.is_null());
        machine.clear_gc_state();
    }
}
