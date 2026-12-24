//! Selective promotion and mandatory sibling fixup form one no-mutator interval.
//!
//! The raw collector owns both the exact source walk and Cheney graph copier.
//! Preparation rejects preexisting Forwarded headers and reserves both copies'
//! scratch before mutation. Copying reuses that authenticated source map; only
//! this operation may introduce forwarding between promotion and sibling fixup.
//!
//! Arena compaction ([`compact_descriptor_arenas`]) is the same copy with its
//! SOURCE generalized from one nursery range to a set of retiring arenas. It
//! shares the Cheney loop, the `Forwarded` header protocol and this module's
//! failure discipline. Preparation refusals leave both spaces untouched.
//! A failure after copying starts retires the invocation and retains both
//! spaces.

use super::raw::{self, CopyFailureOrigin, DescriptorSpace};
use crate::descriptor_region::{
    DescriptorArena, DescriptorOldSpace, DescriptorSourceSpace, StableReference,
};
use crate::execution_descriptor::DescriptorTraceError;
use crate::external_storage::{ExternalPayloadOwner, ExternalStorageKind};

#[derive(Debug)]
pub struct PromotionResult {
    pub promoted_bytes: usize,
    pub nursery_bytes: usize,
    /// Payloads expanded while copying the selected graph. Sibling fixup
    /// deliberately has a fresh scratch set and is not included here.
    pub promoted_external_payloads: Vec<(usize, ExternalStorageKind)>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PromotionPhase {
    SelectedGraph,
    SiblingFixup,
    ArenaCompaction,
    /// The graph copy finished, but publication bookkeeping failed.
    PostCopy,
}

/// One bounded failure capsule. It keeps the original cause and records only
/// addresses already read by the copier, never a heap view across failure.
#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
#[error("{cause} (phase={phase:?}, origin={origin:#x?})")]
pub struct PromotionDiagnostic {
    pub cause: DescriptorTraceError,
    pub phase: PromotionPhase,
    pub origin: Option<CopyFailureOrigin>,
}

impl PromotionDiagnostic {
    pub fn post_copy(cause: DescriptorTraceError) -> Self {
        Self {
            cause,
            phase: PromotionPhase::PostCopy,
            origin: None,
        }
    }

    fn copying(
        phase: PromotionPhase,
        cause: DescriptorTraceError,
        space: &DescriptorSpace,
    ) -> Self {
        Self {
            cause,
            phase,
            origin: space.copy_failure_origin(),
        }
    }
}

/// Preparation has not changed objects. Incomplete means roots or either heap
/// may already have changed: retain all owners and permanently retire the
/// invocation, even if the underlying cause is ordinarily a resource failure.
#[derive(Debug, thiserror::Error)]
pub enum PromotionFailure {
    #[error("promotion preparation: {0}")]
    Preparation(DescriptorTraceError),
    #[error("incomplete promotion; invocation must retire: {0}")]
    Incomplete(PromotionDiagnostic),
}

// SAFETY: the borrowed arenas own their descriptors and do not move or
// mutate their storage during admission.
unsafe impl DescriptorOldSpace for &[DescriptorArena] {
    fn admit(&self, encoded: usize) -> Result<Option<StableReference>, DescriptorTraceError> {
        for arena in *self {
            if let Some(reference) = arena.admit(encoded)? {
                return Ok(Some(reference));
            }
        }
        Ok(None)
    }
}

struct PromotedAndOld<'a> {
    promoted: &'a DescriptorArena,
    previous: &'a [DescriptorArena],
}

// SAFETY: both owners remain borrowed throughout fixup; the freshly copied
// region was sealed before this view is constructed. No mutator can run here.
unsafe impl DescriptorOldSpace for PromotedAndOld<'_> {
    fn admit(&self, encoded: usize) -> Result<Option<StableReference>, DescriptorTraceError> {
        match self.promoted.admit(encoded)? {
            Some(reference) => Ok(Some(reference)),
            None => self.previous.admit(encoded),
        }
    }
}

/// Size and promote the selected graph, then repair every sibling root.
/// The allocation is issued from the exact source and slots used for copying.
/// `publish` gives it a stable owner before any forwarding writes, returning
/// the previously sealed arenas and the same new allocation.
///
/// # Safety
/// The nursery, spare, old arenas and complete root snapshot are disjoint,
/// initialized and exclusively owned through success, error and native unwind.
/// Root slots in old objects may be part of the snapshot. No mutator may run
/// during sizing, publication or either copy. The external owner supplies the
/// same authenticated spans throughout that interval. On success publish the
/// spare nursery immediately. On Incomplete do not execute, observe or discard
/// either live space.
#[allow(
    clippy::too_many_arguments,
    reason = "promotion keeps source, root sets, spare, descriptors and storage owners explicit"
)]
pub unsafe fn promote_and_fixup<'d>(
    selected: &[*mut *mut u8],
    all_roots: &[*mut *mut u8],
    from_start: *const u8,
    from_used: usize,
    nursery_spare: &mut [u8],
    descriptors: &mut DescriptorSpace,
    external: &dyn ExternalPayloadOwner,
    publish: impl FnOnce(DescriptorArena) -> (&'d [DescriptorArena], &'d mut DescriptorArena),
) -> Result<PromotionResult, PromotionFailure> {
    use PromotionFailure::{Incomplete, Preparation};
    let (both, arena) = raw::prepare_promotion(
        selected,
        all_roots,
        from_start,
        from_used,
        nursery_spare,
        descriptors,
        external,
    )
    .map_err(Preparation)?;
    // No payload metadata allocation may fail once any root has moved.
    let payload_count = both.payload_count;
    let mut promoted_external_payloads = Vec::new();
    promoted_external_payloads
        .try_reserve_exact(payload_count)
        .map_err(|_| Preparation(DescriptorTraceError::MetadataAllocation))?;
    let expected = arena.allocation_range();
    let (previous, destination) = publish(arena);
    if destination.allocation_range() != expected {
        return Err(Preparation(DescriptorTraceError::MetadataIntegrity));
    }
    let bytes = destination.destination().map_err(Preparation)?;
    let (promoted, mut siblings) = match both.promote(bytes, &previous) {
        Ok(result) => result,
        Err(cause) => {
            return Err(Incomplete(PromotionDiagnostic::copying(
                PromotionPhase::SelectedGraph,
                cause,
                descriptors,
            )))
        }
    };
    let payloads = siblings.visited_external_payloads();
    if promoted.bytes_copied != expected.len() || payloads.len() != payload_count {
        return Err(Incomplete(PromotionDiagnostic::post_copy(
            DescriptorTraceError::MetadataIntegrity,
        )));
    }
    promoted_external_payloads.extend(payloads);
    siblings
        .seal_promoted(destination, promoted.bytes_copied)
        .map_err(|cause| Incomplete(PromotionDiagnostic::post_copy(cause)))?;
    let admitted = PromotedAndOld {
        promoted: destination,
        previous,
    };
    // Source starts/descriptor identities remain those authenticated before
    // promotion. Only this operation has written Forwarded states since then.
    // Updated compression may point at a different descriptor, including an
    // already admitted static/old target; exact-target admission is the proof.
    let nursery = siblings
        .copy(Some(&admitted), Some(external))
        .map_err(|cause| {
            Incomplete(PromotionDiagnostic::copying(
                PromotionPhase::SiblingFixup,
                cause,
                descriptors,
            ))
        })?;
    Ok(PromotionResult {
        promoted_bytes: promoted.bytes_copied,
        nursery_bytes: nursery.bytes_copied,
        promoted_external_payloads,
    })
}

/// The collector has already recorded the unique live payloads. Borrow that
/// selection until the owner settles it so the next walk cannot overwrite it.
pub struct CompactionResult<'space> {
    /// Bytes of live descriptor objects now sealed in the destination arena.
    pub bytes_copied: usize,
    descriptors: &'space DescriptorSpace,
}

impl CompactionResult<'_> {
    pub fn external_payloads(
        &self,
    ) -> impl ExactSizeIterator<Item = (usize, ExternalStorageKind)> + '_ {
        self.descriptors.visited_external_payloads()
    }
}

impl std::fmt::Debug for CompactionResult<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CompactionResult")
            .field("bytes_copied", &self.bytes_copied)
            .field("external_payloads", &self.external_payloads().len())
            .finish()
    }
}

/// Evacuate every object reachable from `roots` out of `source` into one
/// fresh arena, leaving `Forwarded` headers behind and rewriting every root
/// slot in place.
///
/// `roots` must name every slot outside `source` that can reference a source
/// object: the machine's complete root snapshot, each installed program's
/// root-block words, and each nursery object's reference and external-payload
/// slots. Slots INSIDE `source` are not roots -- they travel with the object
/// that owns them and are rewritten by the Cheney scan of the copy.
/// `admitted` is what stays put (the nursery); static regions are admitted by
/// `descriptors` itself.
///
/// # Safety
/// Source, destination and root slots are disjoint, initialized and owned
/// through success, error and native unwind. No generated frame is live and
/// no mutator runs. `external` must satisfy [`ExternalPayloadOwner`]'s
/// authentication and exclusivity contract. On success the caller retires the
/// source allocations without a fallible step; on `Incomplete` it must not
/// execute, observe or discard either space.
pub unsafe fn compact_descriptor_arenas<'space>(
    roots: &[*mut *mut u8],
    source: &dyn DescriptorSourceSpace,
    external_handles: usize,
    destination: &mut DescriptorArena,
    descriptors: &'space mut DescriptorSpace,
    admitted: Option<&dyn DescriptorOldSpace>,
    external: &dyn ExternalPayloadOwner,
) -> Result<CompactionResult<'space>, PromotionFailure> {
    use PromotionFailure::{Incomplete, Preparation};
    let copied = raw::prepare_descriptor_copy_from_space(
        roots,
        source,
        external_handles,
        destination.destination().map_err(Preparation)?,
        descriptors,
    )
    .map_err(Preparation)?
    .copy(admitted, Some(external))
    .map_err(|cause| {
        Incomplete(PromotionDiagnostic::copying(
            PromotionPhase::ArenaCompaction,
            cause,
            descriptors,
        ))
    })?;
    destination
        .seal(copied.bytes_copied, descriptors)
        .map_err(|cause| Incomplete(PromotionDiagnostic::post_copy(cause)))?;
    Ok(CompactionResult {
        bytes_copied: copied.bytes_copied,
        descriptors,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::execution_descriptor::{DescriptorState, ObjectDescriptor, ObjectKind};
    use crate::external_storage::{
        ExternalPointerSlots, ExternalStorageKind, ExternalStorageValidationError,
    };
    use crate::managed_reference::{tag_of, untag};
    use std::rc::Rc;
    use std::sync::Arc;
    use tidepool_repr::execution_schema::{
        Architecture, Endianness, RuntimeRep, StorageLayout, TargetDescriptor,
    };

    fn descriptor() -> Arc<ObjectDescriptor> {
        let target = TargetDescriptor {
            architecture: Architecture::X86_64,
            endianness: Endianness::Little,
            pointer_width: 64,
            word_width: 64,
            abi: "system-v".into(),
            features: Vec::new(),
        };
        Arc::new(
            ObjectDescriptor::constructor(
                1,
                StorageLayout::for_reps(&target, &[RuntimeRep::LiftedRef]).unwrap(),
                None,
            )
            .unwrap(),
        )
    }

    fn publish<'a>(
        previous: &'a [DescriptorArena],
        destination: &'a mut Option<DescriptorArena>,
    ) -> impl FnOnce(DescriptorArena) -> (&'a [DescriptorArena], &'a mut DescriptorArena) {
        move |arena| (previous, destination.insert(arena))
    }

    unsafe fn write_node(
        base: *mut u8,
        offset: usize,
        descriptor: &ObjectDescriptor,
        child: *mut u8,
    ) -> *mut u8 {
        let object = base.add(offset);
        descriptor.initialize_header(object);
        std::ptr::write(
            object.cast::<usize>(),
            descriptor.initial_header_word() | DescriptorState::Live as usize,
        );
        if let Some(&offset) = descriptor.trace_offsets().first() {
            std::ptr::write(object.add(offset as usize).cast(), child);
        }
        object
    }

    unsafe fn write_external(
        base: *mut u8,
        offset: usize,
        descriptor: &ObjectDescriptor,
        published: *mut u8,
    ) -> *mut u8 {
        let object = base.add(offset);
        descriptor.initialize_header(object);
        std::ptr::write(
            object.cast::<usize>(),
            descriptor.initial_header_word() | DescriptorState::Live as usize,
        );
        std::ptr::write(
            object
                .add(descriptor.payload_base() as usize)
                .cast::<*mut u8>(),
            published,
        );
        object
    }

    #[test]
    fn selected_promotion_repairs_unpromoted_sibling_alias() {
        check_shared_child(1, 1);
    }

    #[test]
    fn repeated_promotion_selection_is_independent_of_root_scratch_capacity() {
        // A caller can select the same physical slot through several aliases.
        // Keep the complete snapshot small enough that its scratch cannot
        // incidentally accommodate all those aliases.
        check_shared_child(129, 1);
        check_shared_child(3, 11);
    }

    fn check_shared_child(selections: usize, aliases: usize) {
        let descriptor = descriptor();
        let extent = descriptor.allocation_extent() as usize;
        let source_bytes = extent * 3;
        let mut source = vec![0_u64; source_bytes / 8];
        let mut spare = vec![0_u64; source_bytes / 8];
        let mut descriptors = DescriptorSpace::new([Arc::clone(&descriptor)]).unwrap();
        let mut destination = None;
        let (a, b, c) = unsafe {
            let base = source.as_mut_ptr().cast::<u8>();
            let c = write_node(base, extent * 2, &descriptor, std::ptr::null_mut());
            let c_tagged = c as usize | usize::from(descriptor.tag());
            let b = write_node(base, extent, &descriptor, c_tagged as *mut u8);
            let a = write_node(base, 0, &descriptor, c_tagged as *mut u8);
            (a, b, c)
        };
        let mut selected_root = a;
        let mut sibling_root = b;
        let all_roots = [
            &mut selected_root as *mut *mut u8,
            &mut sibling_root as *mut *mut u8,
        ];
        let selected = vec![all_roots[0]; selections];
        let all_roots = all_roots.repeat(aliases);
        let result = unsafe {
            promote_and_fixup(
                &selected,
                &all_roots,
                source.as_ptr().cast(),
                source_bytes,
                std::slice::from_raw_parts_mut(spare.as_mut_ptr().cast(), source_bytes),
                &mut descriptors,
                &NoPayloads,
                publish(&[], &mut destination),
            )
        }
        .unwrap();
        let destination = destination.unwrap();
        assert_eq!(destination.allocation_range().len(), extent * 2);
        assert_eq!(result.promoted_bytes, extent * 2);
        assert_eq!(result.nursery_bytes, extent);
        let promoted_child = unsafe {
            std::ptr::read(
                selected_root
                    .add(descriptor.trace_offsets()[0] as usize)
                    .cast::<usize>(),
            )
        };
        let sibling_child = unsafe {
            std::ptr::read(
                sibling_root
                    .add(descriptor.trace_offsets()[0] as usize)
                    .cast::<usize>(),
            )
        };
        assert_eq!(untag(promoted_child), untag(sibling_child));
        assert_eq!(
            untag(promoted_child),
            untag(destination.allocation_range().start + extent)
        );
        let _ = c;
    }

    /// Exhaust all three-node functional graphs (including cycles, shared
    /// children, and null leaves) and every subset of their root slots. Keep
    /// the scratch across changing graphs to exercise both shrinking sets.
    #[test]
    fn promotion_and_fixup_partition_the_reachable_graph_by_physical_slot() {
        let descriptor = descriptor();
        let extent = descriptor.allocation_extent() as usize;
        let bytes = 3 * extent;
        let mut descriptors = DescriptorSpace::new([descriptor.clone()]).unwrap();
        for graph in 0..64usize {
            let edges = [0, 1, 2].map(|i| (graph >> (2 * i)) & 3);
            for mask in 0..8usize {
                let mut promoted = mask;
                for _ in 0..3 {
                    for (i, &to) in edges.iter().enumerate() {
                        if promoted & (1 << i) != 0 && to < 3 {
                            promoted |= 1 << to;
                        }
                    }
                }
                let mut source = vec![0u64; bytes / 8];
                let mut spare = vec![0u64; bytes / 8];
                let mut arena = None;
                let base = source.as_mut_ptr().cast::<u8>();
                let mut roots = [0, 1, 2].map(|i| unsafe {
                    let child = if edges[i] == 3 {
                        std::ptr::null_mut()
                    } else {
                        (base.add(edges[i] * extent) as usize | usize::from(descriptor.tag()))
                            as *mut u8
                    };
                    write_node(base, i * extent, &descriptor, child)
                });
                let slots = roots.each_mut().map(std::ptr::from_mut);
                let all = [slots[1], slots[0], slots[1], slots[2]];
                let selection: Vec<_> = [2, 0, 1, 0, 2]
                    .into_iter()
                    .filter(|&i| mask & (1 << i) != 0)
                    .map(|i| slots[i])
                    .collect();
                let result = unsafe {
                    promote_and_fixup(
                        &selection,
                        &all,
                        base,
                        bytes,
                        std::slice::from_raw_parts_mut(spare.as_mut_ptr().cast(), bytes),
                        &mut descriptors,
                        &NoPayloads,
                        publish(&[], &mut arena),
                    )
                }
                .unwrap();
                assert_eq!(
                    result.promoted_bytes,
                    extent * promoted.count_ones() as usize
                );
                let arena = arena.unwrap();
                assert_eq!(arena.allocation_range().len(), result.promoted_bytes);
                assert_eq!(result.nursery_bytes, bytes - result.promoted_bytes);
                let mut seen = std::collections::HashSet::new();
                for (i, &root) in roots.iter().enumerate() {
                    let (start, len) = if promoted & (1 << i) != 0 {
                        (arena.allocation_range().start, result.promoted_bytes)
                    } else {
                        (spare.as_ptr() as usize, result.nursery_bytes)
                    };
                    let raw = untag(root as usize);
                    assert!(
                        (start..start + len).contains(&raw) && (raw - start).is_multiple_of(extent)
                    );
                    assert!(seen.insert(raw));
                    // Only read from an exact destination start in the checked prefix.
                    let child = unsafe {
                        ((raw + descriptor.trace_offsets()[0] as usize) as *const usize).read()
                    };
                    if edges[i] == 3 {
                        assert_eq!(child, 0);
                    } else {
                        assert_eq!(untag(child), untag(roots[edges[i]] as usize));
                        assert_eq!(tag_of(child), descriptor.tag());
                    }
                }
            }
        }
    }

    unsafe fn write_update(object: *mut u8, thunk: &ObjectDescriptor, target: usize) {
        object
            .cast::<usize>()
            .write(thunk.initial_header_word() | DescriptorState::Updated as usize);
        object.add(8).cast::<usize>().write(target);
    }

    #[test]
    fn sibling_updates_require_an_evaluated_target_after_promotion() {
        let layout = descriptor().payload().clone();
        for (kind, state) in [
            (ObjectKind::Thunk, DescriptorState::Live),
            (ObjectKind::Thunk, DescriptorState::Evaluating),
            (ObjectKind::Continuation, DescriptorState::Live),
        ] {
            let thunk =
                Arc::new(ObjectDescriptor::new(ObjectKind::Thunk, layout.clone(), None).unwrap());
            let target = Arc::new(ObjectDescriptor::new(kind, layout.clone(), None).unwrap());
            let mut descriptors = DescriptorSpace::new([thunk.clone(), target.clone()]).unwrap();
            let extent = target.allocation_extent() as usize;
            let bytes = extent + thunk.allocation_extent() as usize;
            let mut from = vec![0_u64; bytes / 8];
            let mut spare = vec![0_u64; bytes / 8];
            let mut destination = None;
            let mut selected = from.as_mut_ptr().cast::<u8>();
            let failure = unsafe {
                selected
                    .cast::<usize>()
                    .write(target.initial_header_word() | state as usize);
                let mut sibling = selected.add(extent);
                write_update(sibling, &thunk, selected as usize);
                let roots = [&mut selected as *mut *mut u8, &mut sibling as *mut *mut u8];
                promote_and_fixup(
                    &roots[..1],
                    &roots,
                    from.as_ptr().cast(),
                    bytes,
                    std::slice::from_raw_parts_mut(spare.as_mut_ptr().cast(), bytes),
                    &mut descriptors,
                    &NoPayloads,
                    publish(&[], &mut destination),
                )
            }
            .expect_err("moving a target cannot make it an evaluated result");
            let PromotionFailure::Incomplete(diagnostic) = failure else {
                panic!("the target itself is a valid object");
            };
            assert_eq!(diagnostic.phase, PromotionPhase::SiblingFixup);
            assert_eq!(diagnostic.cause, DescriptorTraceError::InvalidUpdatedTarget);
        }
    }

    #[test]
    fn old_indirection_keeps_its_remembered_young_result() {
        let result = descriptor();
        let thunk = Arc::new(
            ObjectDescriptor::new(ObjectKind::Thunk, result.payload().clone(), None).unwrap(),
        );
        let mut descriptors = DescriptorSpace::new([thunk.clone(), result.clone()]).unwrap();
        let extent = thunk.allocation_extent() as usize;
        let size = result.allocation_extent() as usize;
        let bytes = extent * 2 + size;
        let mut from = vec![0_u64; bytes / 8];
        let mut spare = vec![0_u64; bytes / 8];
        let mut old = DescriptorArena::reserve(extent, &mut descriptors).unwrap();
        let old_thunk = old.destination().unwrap().as_mut_ptr();
        let mut destination = None;
        let mut selected = from.as_mut_ptr().cast::<u8>();
        let mut sibling = unsafe { selected.add(extent) };
        let tag = usize::from(result.tag());
        // Both young updates terminate at an old update. Its remembered
        // slot belongs to the sibling copy even when the old thunk is reached first.
        let copied = unsafe {
            let young = write_node(selected, 2 * extent, &result, std::ptr::null_mut());
            write_update(old_thunk, &thunk, young as usize | tag);
            old.seal(extent, &mut descriptors).unwrap();
            write_update(selected, &thunk, old_thunk as usize);
            write_update(sibling, &thunk, selected as usize);
            let roots = [
                &mut selected as *mut *mut u8,
                &mut sibling as *mut *mut u8,
                old_thunk.add(8).cast::<*mut u8>(),
            ];
            promote_and_fixup(
                &roots[..1],
                &roots,
                from.as_ptr().cast(),
                bytes,
                std::slice::from_raw_parts_mut(spare.as_mut_ptr().cast(), bytes),
                &mut descriptors,
                &NoPayloads,
                publish(std::slice::from_ref(&old), &mut destination),
            )
            .unwrap()
        };
        assert_eq!(copied.promoted_bytes, 0);
        assert_eq!(copied.nursery_bytes, size);
        assert_eq!([selected, sibling], [old_thunk; 2]);
        assert_eq!(
            unsafe { old_thunk.add(8).cast::<usize>().read() },
            spare.as_ptr() as usize | tag
        );
    }

    #[test]
    fn promotion_counts_an_evaluating_cycle_but_elides_updated_thunks() {
        let node = descriptor();
        let layout =
            |kind| Arc::new(ObjectDescriptor::new(kind, node.payload().clone(), None).unwrap());
        let continuation = layout(ObjectKind::Continuation);
        let thunk = layout(ObjectKind::Thunk);
        let mut descriptors =
            DescriptorSpace::new([node.clone(), thunk.clone(), continuation.clone()]).unwrap();
        let extent = node.allocation_extent() as usize;
        assert_eq!(thunk.allocation_extent() as usize, extent);
        assert_eq!(continuation.allocation_extent() as usize, extent);
        let bytes = 4 * extent;
        let mut source = vec![0_u64; bytes / 8];
        let mut spare = vec![0_u64; bytes / 8];
        let base = source.as_mut_ptr().cast::<u8>();
        // The cycle is continuation -> evaluating -> updated -> node -> continuation.
        // Only the updated cell can be bypassed.
        unsafe {
            write_node(base, 0, &continuation, base.add(extent));
            let evaluating = write_node(base, extent, &thunk, base.add(2 * extent));
            evaluating
                .cast::<usize>()
                .write(thunk.initial_header_word() | DescriptorState::Evaluating as usize);
            let target = base.add(3 * extent) as usize | usize::from(node.tag());
            let updated = base.add(2 * extent);
            updated
                .cast::<usize>()
                .write(thunk.initial_header_word() | DescriptorState::Updated as usize);
            updated.add(8).cast::<usize>().write(target);
            write_node(base, 3 * extent, &node, base);
        }
        let mut roots = [base, unsafe { base.add(2 * extent) }];
        let slots = roots.each_mut().map(std::ptr::from_mut);
        let mut arena = None;
        let result = unsafe {
            promote_and_fixup(
                &slots[..1],
                &slots,
                base,
                bytes,
                std::slice::from_raw_parts_mut(spare.as_mut_ptr().cast(), bytes),
                &mut descriptors,
                &NoPayloads,
                publish(&[], &mut arena),
            )
        }
        .unwrap();
        let arena = arena.unwrap();
        assert_eq!(arena.allocation_range().len(), 3 * extent);
        assert_eq!(result.promoted_bytes, 3 * extent);
        assert_eq!(result.nursery_bytes, 0);
        let child = |encoded, layout: &ObjectDescriptor, state| {
            assert_eq!(
                arena.admit(encoded).unwrap().map(StableReference::encoded),
                Some(encoded)
            );
            let object = untag(encoded) as *mut u8;
            unsafe {
                assert_eq!(layout.state(object, extent).unwrap(), state);
                object
                    .add(layout.trace_offsets()[0] as usize)
                    .cast::<usize>()
                    .read()
            }
        };
        let evaluating = child(roots[0] as usize, &continuation, DescriptorState::Live);
        let target = child(evaluating, &thunk, DescriptorState::Evaluating);
        assert_eq!(target, roots[1] as usize);
        assert_eq!(tag_of(target), node.tag());
        assert_eq!(
            child(target, &node, DescriptorState::Live),
            roots[0] as usize
        );
    }

    #[test]
    fn short_fixup_destination_refuses_before_promotion() {
        let descriptor = descriptor();
        let extent = descriptor.allocation_extent() as usize;
        let mut source = vec![0u64; extent / 8];
        let mut spare = vec![0u64; extent / 8 - 1];
        let mut descriptors = DescriptorSpace::new([descriptor.clone()]).unwrap();
        let mut arena = None;
        let base = source.as_mut_ptr().cast::<u8>();
        let mut root = unsafe { write_node(base, 0, &descriptor, std::ptr::null_mut()) };
        let roots = [std::ptr::from_mut(&mut root)];
        let initial = source.clone();
        let rejection = unsafe {
            promote_and_fixup(
                &roots,
                &roots,
                base,
                extent,
                std::slice::from_raw_parts_mut(spare.as_mut_ptr().cast(), extent - 8),
                &mut descriptors,
                &NoPayloads,
                publish(&[], &mut arena),
            )
        }
        .unwrap_err();
        assert!(matches!(rejection,PromotionFailure::Preparation(
            DescriptorTraceError::InsufficientSpace{required,available}
        ) if required==extent && available==extent-8));
        assert_eq!(initial, source);
        assert_eq!(root, base);
        assert!(arena.is_none(), "no destination was published");
    }

    #[test]
    fn incomplete_promotion_retains_forwarded_destination_state() {
        let descriptor = descriptor();
        let extent = descriptor.allocation_extent() as usize;
        let source_bytes = extent;
        let mut source = vec![0_u64; source_bytes / 8];
        let mut spare = vec![0_u64; source_bytes / 8];
        let mut descriptors = DescriptorSpace::new([Arc::clone(&descriptor)]).unwrap();
        let mut destination = None;
        let root_object = unsafe {
            let base = source.as_mut_ptr().cast::<u8>();
            write_node(base, 0, &descriptor, (base as usize + 8) as *mut u8)
        };
        let mut root = root_object;
        let roots = [&mut root as *mut *mut u8];
        let failure = unsafe {
            promote_and_fixup(
                &roots,
                &roots,
                source.as_ptr().cast(),
                source_bytes,
                std::slice::from_raw_parts_mut(spare.as_mut_ptr().cast(), source_bytes),
                &mut descriptors,
                &NoPayloads,
                publish(&[], &mut destination),
            )
        }
        .unwrap_err();
        let PromotionFailure::Incomplete(diagnostic) = failure else {
            panic!("a failed copy must retain its owners");
        };
        assert_eq!(diagnostic.phase, PromotionPhase::SelectedGraph);
        assert_eq!(
            diagnostic.cause,
            DescriptorTraceError::InvalidManagedPointer {
                address: root_object as usize + 8
            }
        );
        assert!(matches!(diagnostic.origin,
            Some(CopyFailureOrigin { edge: raw::CopyEdge::ObjectField { descriptor: header, offset, value, .. }, indirection: None })
                if header == descriptor.initial_header_word()
                    && offset == descriptor.trace_offsets()[0] as usize
                    && value == root_object as usize + 8));
        let state = unsafe { descriptor.state(root_object, extent) }.unwrap();
        assert_eq!(state, DescriptorState::Forwarded);
        assert!(!destination.unwrap().allocation_range().is_empty());
    }

    #[test]
    fn sibling_failure_names_the_root_and_resets_copy_provenance() {
        let descriptor = descriptor();
        let extent = descriptor.allocation_extent() as usize;
        let mut descriptors = DescriptorSpace::new([Arc::clone(&descriptor)]).unwrap();
        for corrupt_sibling in [true, false] {
            let mut source = vec![0_u64; extent / 8];
            let mut spare = vec![0_u64; extent / 8];
            let mut destination = None;
            let mut selected = unsafe {
                write_node(
                    source.as_mut_ptr().cast(),
                    0,
                    &descriptor,
                    std::ptr::null_mut(),
                )
            };
            let invalid = 0xdead_0008;
            let mut sibling = if corrupt_sibling {
                invalid as *mut u8
            } else {
                selected
            };
            let roots = [&mut selected as *mut *mut u8, &mut sibling as *mut *mut u8];
            let result = unsafe {
                promote_and_fixup(
                    &roots[..1],
                    &roots,
                    source.as_ptr().cast(),
                    extent,
                    std::slice::from_raw_parts_mut(spare.as_mut_ptr().cast(), extent),
                    &mut descriptors,
                    &NoPayloads,
                    publish(&[], &mut destination),
                )
            };
            if corrupt_sibling {
                let PromotionFailure::Incomplete(diagnostic) = result.unwrap_err() else {
                    panic!("sibling copy has already followed promotion");
                };
                assert_eq!(diagnostic.phase, PromotionPhase::SiblingFixup);
                assert_eq!(
                    diagnostic.cause,
                    DescriptorTraceError::InvalidManagedPointer { address: invalid }
                );
                assert_eq!(
                    diagnostic.origin,
                    Some(CopyFailureOrigin {
                        edge: raw::CopyEdge::Root {
                            slot: roots[1] as usize,
                            value: invalid
                        },
                        indirection: None,
                    })
                );
                assert_eq!(destination.unwrap().bytes_used(), extent);
            } else {
                result.unwrap();
                assert_eq!(descriptors.copy_failure_origin(), None);
            }
        }
    }

    #[test]
    fn updated_target_failure_names_only_the_admitted_thunk_hop() {
        let field = descriptor();
        let thunk = Arc::new(
            ObjectDescriptor::new(
                crate::execution_descriptor::ObjectKind::Thunk,
                field.payload().clone(),
                None,
            )
            .unwrap(),
        );
        let extent = thunk.allocation_extent() as usize;
        let mut source = vec![0_u64; extent / 8];
        let mut spare = vec![0_u64; extent / 8];
        let mut descriptors = DescriptorSpace::new([Arc::clone(&thunk)]).unwrap();
        let mut destination = None;
        let invalid = 0xdead_0008;
        let mut root = source.as_mut_ptr().cast::<u8>();
        unsafe {
            thunk.initialize_header(root);
            root.cast::<usize>()
                .write(thunk.initial_header_word() | DescriptorState::Updated as usize);
            root.add(8).cast::<usize>().write(invalid);
        }
        let roots = [&mut root as *mut *mut u8];
        let failure = unsafe {
            promote_and_fixup(
                &roots,
                &roots,
                source.as_ptr().cast(),
                extent,
                std::slice::from_raw_parts_mut(spare.as_mut_ptr().cast(), extent),
                &mut descriptors,
                &NoPayloads,
                publish(&[], &mut destination),
            )
        }
        .unwrap_err();
        let PromotionFailure::Incomplete(diagnostic) = failure else {
            panic!("copy failed")
        };
        assert_eq!(diagnostic.phase, PromotionPhase::SelectedGraph);
        assert_eq!(
            diagnostic.cause,
            DescriptorTraceError::InvalidManagedPointer { address: invalid }
        );
        assert_eq!(
            diagnostic.origin,
            Some(CopyFailureOrigin {
                edge: raw::CopyEdge::Root {
                    slot: roots[0] as usize,
                    value: root as usize
                },
                indirection: Some(raw::CopyIndirection {
                    object: root as usize,
                    descriptor: thunk.initial_header_word(),
                    state: DescriptorState::Updated,
                    target: invalid,
                }),
            })
        );
    }

    #[test]
    fn old_target_nursery_field_is_rewritten_during_fixup() {
        let descriptor = descriptor();
        let extent = descriptor.allocation_extent() as usize;
        let mut source = vec![0_u64; extent / 8];
        let mut spare = vec![0_u64; extent / 8];
        let mut descriptors = DescriptorSpace::new([Arc::clone(&descriptor)]).unwrap();
        let mut destination = None;
        let mut previous = DescriptorArena::reserve(extent, &mut descriptors).unwrap();
        let source_object = unsafe {
            write_node(
                source.as_mut_ptr().cast(),
                0,
                &descriptor,
                std::ptr::null_mut(),
            )
        };
        let old_object = unsafe {
            let object = previous.destination().unwrap().as_mut_ptr();
            descriptor.initialize_header(object);
            std::ptr::write(
                object.cast::<usize>(),
                descriptor.initial_header_word() | DescriptorState::Live as usize,
            );
            std::ptr::write(
                object
                    .add(descriptor.trace_offsets()[0] as usize)
                    .cast::<usize>(),
                source_object as usize | usize::from(descriptor.tag()),
            );
            object
        };
        previous.seal(extent, &mut descriptors).unwrap();
        let old_field =
            unsafe { old_object.add(descriptor.trace_offsets()[0] as usize) as *mut *mut u8 };
        let mut source_root = source_object;
        let all_roots = [&mut source_root as *mut *mut u8, old_field];
        let selected = [all_roots[0]];
        unsafe {
            promote_and_fixup(
                &selected,
                &all_roots,
                source.as_ptr().cast(),
                extent,
                std::slice::from_raw_parts_mut(spare.as_mut_ptr().cast(), extent),
                &mut descriptors,
                &NoPayloads,
                publish(std::slice::from_ref(&previous), &mut destination),
            )
        }
        .unwrap();
        let old_value = unsafe { *old_field as usize };
        assert_eq!(untag(old_value), untag(source_root as usize));
        assert_ne!(untag(old_value), source_object as usize);
    }

    struct Arenas<'a>(&'a [DescriptorArena]);

    // SAFETY: the test arenas stay borrowed and unmoved for the whole copy.
    unsafe impl DescriptorSourceSpace for Arenas<'_> {
        fn locate_start(&self, address: usize) -> Result<Option<usize>, DescriptorTraceError> {
            for arena in self.0 {
                if let Some(available) = arena.locate_start(address)? {
                    return Ok(Some(available));
                }
            }
            Ok(None)
        }
        fn covers_slot(&self, address: usize) -> bool {
            self.0.iter().any(|arena| arena.covers_slot(address))
        }
        fn overlaps_range(&self, start: usize, end: usize) -> bool {
            self.0.iter().any(|arena| arena.overlaps_range(start, end))
        }
        fn source_bytes(&self) -> usize {
            self.0.iter().map(DescriptorArena::bytes_used).sum()
        }
    }

    /// Two arenas, a cross-arena edge shared by two roots, one dead object:
    /// compaction copies the live pair once, forwards both roots to it, and
    /// leaves the dead object behind.
    #[test]
    fn arena_compaction_copies_a_shared_cross_arena_graph_once() {
        let descriptor = descriptor();
        let extent = descriptor.allocation_extent() as usize;
        let mut descriptors = DescriptorSpace::new([Arc::clone(&descriptor)]).unwrap();
        let mut first = DescriptorArena::reserve(extent * 2, &mut descriptors).unwrap();
        let mut second = DescriptorArena::reserve(extent, &mut descriptors).unwrap();
        let tag = usize::from(descriptor.tag());
        let child = unsafe {
            let child = write_node(
                second.destination().unwrap().as_mut_ptr(),
                0,
                &descriptor,
                std::ptr::null_mut(),
            );
            let base = first.destination().unwrap().as_mut_ptr();
            write_node(base, 0, &descriptor, (child as usize | tag) as *mut u8);
            write_node(base, extent, &descriptor, std::ptr::null_mut());
            child
        };
        first.seal(extent * 2, &mut descriptors).unwrap();
        second.seal(extent, &mut descriptors).unwrap();
        let parent = first.allocation_range().start as *mut u8;
        let arenas = [first, second];
        let mut parent_root = (parent as usize | tag) as *mut u8;
        let mut child_root = (child as usize | tag) as *mut u8;
        let roots = [
            &mut parent_root as *mut *mut u8,
            &mut child_root as *mut *mut u8,
        ];
        let mut destination = DescriptorArena::reserve(extent * 3, &mut descriptors).unwrap();
        let result = unsafe {
            compact_descriptor_arenas(
                &roots,
                &Arenas(&arenas),
                0,
                &mut destination,
                &mut descriptors,
                None,
                &NoPayloads,
            )
        }
        .unwrap();
        assert_eq!(result.bytes_copied, extent * 2);
        assert_eq!(destination.bytes_used(), extent * 2);
        let range = destination.allocation_range();
        assert!(range.contains(&untag(parent_root as usize)));
        let field = unsafe {
            std::ptr::read(
                (untag(parent_root as usize) as *const u8)
                    .add(descriptor.trace_offsets()[0] as usize)
                    .cast::<usize>(),
            )
        };
        assert_eq!(
            field, child_root as usize,
            "the shared child is copied once"
        );
        assert_eq!(tag_of(field), descriptor.tag());
        assert_eq!(
            unsafe { descriptor.state(child, extent) }.unwrap(),
            DescriptorState::Forwarded
        );
        assert_eq!(
            unsafe { descriptor.state(parent.add(extent), extent) }.unwrap(),
            DescriptorState::Live,
            "the dead object is never visited"
        );

        let invalid = 0xdead_0008;
        let mut broken = DescriptorArena::reserve(extent, &mut descriptors).unwrap();
        let mut root = unsafe {
            write_node(
                broken.destination().unwrap().as_mut_ptr(),
                0,
                &descriptor,
                invalid as *mut u8,
            )
        };
        broken.seal(extent, &mut descriptors).unwrap();
        let source = [broken];
        let roots = [&mut root as *mut *mut u8];
        let mut destination = DescriptorArena::reserve(extent, &mut descriptors).unwrap();
        let failure = unsafe {
            compact_descriptor_arenas(
                &roots,
                &Arenas(&source),
                0,
                &mut destination,
                &mut descriptors,
                None,
                &NoPayloads,
            )
        }
        .unwrap_err();
        let PromotionFailure::Incomplete(diagnostic) = failure else {
            panic!("arena copy failed")
        };
        assert_eq!(diagnostic.phase, PromotionPhase::ArenaCompaction);
        assert_eq!(
            diagnostic.cause,
            DescriptorTraceError::InvalidManagedPointer { address: invalid }
        );
        assert!(matches!(diagnostic.origin,
            Some(CopyFailureOrigin { edge: raw::CopyEdge::ObjectField { descriptor: header, offset, value, .. }, indirection: None })
                if header == descriptor.initial_header_word() && offset == descriptor.trace_offsets()[0] as usize && value == invalid));
    }

    struct NoPayloads;

    // SAFETY: owns no payloads; every lookup is refused.
    unsafe impl ExternalPayloadOwner for NoPayloads {
        fn slots(
            &self,
            published: *mut u8,
            _kind: ExternalStorageKind,
        ) -> Result<ExternalPointerSlots, ExternalStorageValidationError> {
            Err(ExternalStorageValidationError::Untracked(
                published as usize,
            ))
        }
    }

    #[test]
    fn selected_external_alias_promotes_payload_once_and_fixup_reuses_old_leaf() {
        struct Payload {
            slot: std::cell::UnsafeCell<*mut u8>,
            reads: std::cell::Cell<usize>,
        }
        // SAFETY: the test owner remains live and is accessed only by the
        // single-threaded collector during this copy.
        unsafe impl crate::external_storage::ExternalPayloadOwner for Payload {
            fn slots(
                &self,
                published: *mut u8,
                kind: ExternalStorageKind,
            ) -> Result<ExternalPointerSlots, ExternalStorageValidationError> {
                if published != self.slot.get().cast() {
                    return Err(ExternalStorageValidationError::Untracked(
                        published as usize,
                    ));
                }
                if kind != ExternalStorageKind::BoxedArray {
                    return Err(ExternalStorageValidationError::KindMismatch {
                        expected: kind,
                        actual: ExternalStorageKind::BoxedArray,
                    });
                }
                self.reads.set(self.reads.get() + 1);
                // SAFETY: this span is the owner-authenticated one-slot view.
                Ok(unsafe { ExternalPointerSlots::from_validated(self.slot.get(), 1) })
            }
        }

        let target = TargetDescriptor {
            architecture: Architecture::X86_64,
            endianness: Endianness::Little,
            pointer_width: 64,
            word_width: 64,
            abi: "system-v".into(),
            features: Vec::new(),
        };
        let external =
            Arc::new(ObjectDescriptor::external(ExternalStorageKind::BoxedArray, &target).unwrap());
        let leaf = descriptor();
        let extent = external.allocation_extent() as usize;
        assert_eq!(extent, leaf.allocation_extent() as usize);
        let source_bytes = extent * 4;
        let mut source = vec![0_u64; source_bytes / 8];
        let mut spare = vec![0_u64; source_bytes / 8];
        let mut descriptors =
            DescriptorSpace::new([Arc::clone(&external), Arc::clone(&leaf)]).unwrap();
        let mut destination = None;
        let (selected_object, sibling_object, payload) = unsafe {
            let base = source.as_mut_ptr().cast::<u8>();
            let payload = Rc::new(Payload {
                slot: std::cell::UnsafeCell::new(std::ptr::null_mut()),
                reads: std::cell::Cell::new(0),
            });
            let published = payload.slot.get().cast::<u8>();
            let selected = write_external(base, 0, &external, published);
            let sibling = write_external(base, extent, &external, published);
            // A second wrapper in the selected graph closes a cycle through
            // the same physical payload. The sibling uses it again in fixup.
            let alias = write_external(base, 3 * extent, &external, published);
            let child = write_node(base, 2 * extent, &leaf, alias);
            payload
                .slot
                .get()
                .write((child as usize | usize::from(leaf.tag())) as *mut u8);
            (selected, sibling, payload)
        };
        let mut selected_root = selected_object;
        let mut sibling_root = sibling_object;
        let all_roots = [
            &mut selected_root as *mut *mut u8,
            &mut sibling_root as *mut *mut u8,
        ];
        let selected = [all_roots[0]];
        let result = unsafe {
            promote_and_fixup(
                &selected,
                &all_roots,
                source.as_ptr().cast(),
                source_bytes,
                std::slice::from_raw_parts_mut(spare.as_mut_ptr().cast(), source_bytes),
                &mut descriptors,
                &*payload,
                publish(&[], &mut destination),
            )
        }
        .unwrap();
        let destination = destination.unwrap();
        assert_eq!(destination.allocation_range().len(), extent * 3);
        assert_eq!(result.promoted_bytes, extent * 3);
        assert_eq!(result.nursery_bytes, extent);
        assert_eq!(result.promoted_external_payloads.len(), 1);
        assert_eq!(
            result.promoted_external_payloads[0],
            (payload.slot.get() as usize, ExternalStorageKind::BoxedArray)
        );
        let payload_value = unsafe { *payload.slot.get() as usize };
        assert_eq!(
            untag(payload_value),
            destination.allocation_range().start + extent
        );
        assert_eq!(tag_of(payload_value), leaf.tag());
        assert!(payload.reads.get() <= 3, "at most one lookup per phase");
        let alias = unsafe { ((untag(payload_value) + 8) as *const usize).read() };
        assert_eq!(alias, destination.allocation_range().start + 2 * extent);

        // A later copy authenticates the same external owner but refuses its
        // corrupt managed element without reading the element's target.
        let invalid = 0xdead_0008;
        unsafe { *payload.slot.get() = invalid as *mut u8 };
        let mut next_source = vec![0_u64; extent / 8];
        let mut next_spare = vec![0_u64; extent / 8];
        let mut next_destination = None;
        let mut next_root = unsafe {
            write_external(
                next_source.as_mut_ptr().cast(),
                0,
                &external,
                payload.slot.get().cast(),
            )
        };
        let roots = [&mut next_root as *mut *mut u8];
        // Refusing access to a payload during sizing leaves storage untouched.
        // An authenticated payload containing a bad edge instead fails during
        // copying, with the failing slot and its original cause preserved.
        let refusal = unsafe {
            promote_and_fixup(
                &roots,
                &roots,
                next_source.as_ptr().cast(),
                extent,
                std::slice::from_raw_parts_mut(next_spare.as_mut_ptr().cast(), extent),
                &mut descriptors,
                &NoPayloads,
                publish(&[], &mut next_destination),
            )
        }
        .unwrap_err();
        assert!(matches!(
            refusal,
            PromotionFailure::Preparation(DescriptorTraceError::ExternalPayload(
                ExternalStorageValidationError::Untracked(published)
            )) if published == payload.slot.get() as usize
        ));
        assert!(next_destination.is_none());
        assert_eq!(next_root, next_source.as_mut_ptr().cast());
        assert_eq!(
            unsafe { external.state(next_root, extent) }.unwrap(),
            DescriptorState::Live
        );
        let failure = unsafe {
            promote_and_fixup(
                &roots,
                &roots,
                next_source.as_ptr().cast(),
                extent,
                std::slice::from_raw_parts_mut(next_spare.as_mut_ptr().cast(), extent),
                &mut descriptors,
                &*payload,
                publish(&[], &mut next_destination),
            )
        }
        .unwrap_err();
        let PromotionFailure::Incomplete(diagnostic) = failure else {
            panic!("external copy failed")
        };
        assert_eq!(diagnostic.phase, PromotionPhase::SelectedGraph);
        assert_eq!(
            diagnostic.cause,
            DescriptorTraceError::InvalidManagedPointer { address: invalid }
        );
        assert!(matches!(diagnostic.origin,
            Some(CopyFailureOrigin { edge: raw::CopyEdge::ExternalSlot { descriptor: header, payload: published, kind: ExternalStorageKind::BoxedArray, slot, value, .. }, indirection: None })
                if header == external.initial_header_word() && published == payload.slot.get() as usize
                    && slot == payload.slot.get() as usize && value == invalid));
    }
}
