//! Non-forcing, bounded materialization while invocation storage remains owned.

use std::borrow::Cow;
use std::cell::Ref;
use std::collections::BTreeMap;
use std::sync::Arc;

use tidepool_bridge::HaskellValue;
use tidepool_heap::execution_descriptor::{
    DescriptorState, DescriptorTraceError, ObjectDescriptor, ObjectKind,
};
use tidepool_heap::external_storage::{
    ExternalPayloadOwner, ExternalStorageKind, ExternalStorageValidationError,
};
use tidepool_heap::managed_reference::{tag_of, tag_valid, untag};
use tidepool_heap::static_region::StaticRegion;
use tidepool_repr::execution_schema::{RuntimeRep, StorageLayout};
use tidepool_repr::Literal;

use super::{ConstructorObservation, DescriptorMeaning, DescriptorMetadata};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AddressOrigin {
    Null,
    Unauthenticated,
}

#[derive(Debug, thiserror::Error)]
pub enum ObservationFailure {
    #[error("cannot observe address: {origin:?}")]
    Address { origin: AddressOrigin },
    #[error("observation budget {limit} exhausted")]
    BudgetExceeded { limit: usize },
    #[error("observation snapshot allocation failed")]
    AllocationFailed,
    #[error("cannot observe {0:?} without forcing or applying it")]
    Unobservable(ObjectKind),
    #[error("representation {0:?} is not a materialized host value")]
    Representation(RuntimeRep),
    #[error(transparent)]
    Integrity(#[from] DescriptorTraceError),
}

fn check_indirection(
    visited: &mut std::collections::HashSet<usize>,
    word: usize,
) -> Result<(), ObservationFailure> {
    visited
        .try_reserve(1)
        .map_err(|_| ObservationFailure::AllocationFailed)?;
    if !visited.insert(untag(word)) {
        return Err(DescriptorTraceError::UpdatedCycle {
            address: untag(word),
        }
        .into());
    }
    Ok(())
}

fn external_observation_error(error: ExternalStorageValidationError) -> ObservationFailure {
    match error {
        ExternalStorageValidationError::BookkeepingAllocation => {
            ObservationFailure::AllocationFailed
        }
        other => ObservationFailure::Integrity(DescriptorTraceError::ExternalPayload(other)),
    }
}

#[derive(Clone, Copy)]
pub(super) struct ObservationSeed {
    pub(super) word: usize,
    pub(super) rep: RuntimeRep,
}

pub(super) struct ObservationBudget {
    pub(super) remaining: usize,
    pub(super) limit: usize,
}

impl ObservationBudget {
    /// Materialization costs one unit per value node and per copied payload
    /// byte. An atomic byte-array leaf cannot bypass the observation bound.
    pub(super) fn charge_bytes(&mut self, bytes: usize) -> Result<(), ObservationFailure> {
        self.remaining = self
            .remaining
            .checked_sub(bytes)
            .ok_or(ObservationFailure::BudgetExceeded { limit: self.limit })?;
        Ok(())
    }

    /// Spend the budget down to nothing, so every later step of a BOUNDED walk
    /// cuts too instead of paying for a partial subtree that can never be
    /// completed. Only a [`crate::observation::BudgetPolicy::Bounded`] decode
    /// calls this, and only where a `Complete` one would have failed.
    pub(super) fn exhaust(&mut self) {
        self.remaining = 0;
    }

    /// The failure a `Complete` decode reports here.
    pub(super) fn exceeded(&self) -> ObservationFailure {
        ObservationFailure::BudgetExceeded { limit: self.limit }
    }
}

pub(super) enum ObservationFrame<X> {
    Leaf(HaskellValue),
    Constructor(tidepool_repr::DataConId, Vec<X>),
}

impl recursion::MappableFrame for ObservationFrame<recursion::PartiallyApplied> {
    type Frame<X> = ObservationFrame<X>;

    fn map_frame<A, B>(input: Self::Frame<A>, mut f: impl FnMut(A) -> B) -> Self::Frame<B> {
        match input {
            ObservationFrame::Leaf(value) => ObservationFrame::Leaf(value),
            ObservationFrame::Constructor(identity, fields) => {
                ObservationFrame::Constructor(identity, fields.into_iter().map(&mut f).collect())
            }
        }
    }
}

/// Header-keyed descriptor lookup. The registry-backed variant borrows the
/// machine's own persistent `descriptor_registry` directly -- no per-call
/// rebuild -- since that map is already maintained incrementally at
/// `PreparedMachine::install` and `release_metadata`. The owned variant backs
/// the `#[cfg(test)]` constructors that build a heap from a bare descriptor
/// list with no machine behind it.
enum DescriptorSource<'a> {
    Registry(&'a BTreeMap<usize, DescriptorMetadata>),
    #[cfg(test)]
    Owned(BTreeMap<usize, Arc<ObjectDescriptor>>),
}

impl DescriptorSource<'_> {
    fn get(&self, header: usize) -> Option<&Arc<ObjectDescriptor>> {
        match self {
            DescriptorSource::Registry(registry) => {
                registry.get(&header).map(|metadata| &metadata.descriptor)
            }
            #[cfg(test)]
            DescriptorSource::Owned(map) => map.get(&header),
        }
    }
}

pub(super) struct ObservationHeap<'a> {
    nursery: &'a [u64],
    /// Every installed program's immutable static image. A pointer is static
    /// iff SOME region in this set admits it -- see [`Self::object`].
    statics: StaticRegions<'a>,
    static_metrics: tidepool_heap::static_region::StaticLookupMetrics,
    old_space: Option<&'a dyn tidepool_heap::descriptor_region::DescriptorOldSpace>,
    descriptors: DescriptorSource<'a>,
    starts: Cow<'a, [u64]>,
    constructors: Option<&'a BTreeMap<usize, ConstructorObservation>>,
    registry: Option<&'a BTreeMap<usize, DescriptorMetadata>>,
    external_owner: Option<&'a crate::machine_state::MachineState>,
}

enum ObjectSearch {
    All,
    HeapOnly,
}

enum StaticRegions<'a> {
    Borrowed(Ref<'a, tidepool_heap::static_region::StaticRegionCatalog>),
    Catalog(&'a tidepool_heap::static_region::StaticRegionCatalog),
    #[cfg_attr(not(test), allow(dead_code))]
    Owned(Vec<&'a StaticRegion>),
}

impl StaticRegions<'_> {
    fn admit(
        &self,
        encoded: usize,
        metrics: &tidepool_heap::static_region::StaticLookupMetrics,
    ) -> Result<Option<&StaticRegion>, DescriptorTraceError> {
        match self {
            Self::Borrowed(regions) => regions.admit(encoded, metrics),
            Self::Catalog(regions) => regions.admit(encoded, metrics),
            Self::Owned(regions) => {
                let mut probes = 0;
                for region in regions {
                    probes += 1;
                    match region.admit(encoded) {
                        Ok(None) => {}
                        result => {
                            metrics.record(regions.len(), probes, result.is_ok());
                            return result.map(|value| value.map(|_| *region));
                        }
                    }
                }
                metrics.record(regions.len(), probes, false);
                Ok(None)
            }
        }
    }
}

/// The initialized prefix is readable until the next force or collection.
/// Both the machine and cursor stay borrowed while a view is alive.
pub(super) fn active_nursery<'a>(
    machine: &'a crate::machine_state::MachineState,
    vmctx: &'a crate::context::VMContext,
) -> Result<&'a [u64], super::ExecutionError> {
    let invalid = || super::run::runtime_error(machine, crate::host_fns::bad_pointer());
    let (start, size) = machine.gc_active_range().ok_or_else(invalid)?;
    let used = (vmctx.alloc_ptr as usize)
        .checked_sub(start as usize)
        .filter(|used| *used <= size && used.is_multiple_of(8))
        .ok_or_else(invalid)?;
    // SAFETY: the machine owns the active buffer and the cursor bounds its initialized prefix.
    Ok(unsafe { std::slice::from_raw_parts(start.cast::<u64>(), used / 8) })
}

/// The index carries its generation and scanned prefix together. A view
/// borrows its bits only until the next force, even when the buffer moves
/// back to the same address after multiple collections.
#[derive(Default)]
pub(super) struct NurseryIndex {
    generation: u64,
    base: usize,
    words: usize,
    starts: Vec<u64>,
}

impl NurseryIndex {
    fn update(
        &mut self,
        nursery: &[u64],
        generation: u64,
        descriptors: &DescriptorSource<'_>,
    ) -> Result<(), ObservationFailure> {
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
                descriptors
                    .get(header & !7)
                    .ok_or(DescriptorTraceError::UnknownDescriptor {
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
                }
                .into());
            }
            let extent = descriptor.allocation_extent() as usize;
            if extent < 16 || !extent.is_multiple_of(8) {
                return Err(DescriptorTraceError::InvalidRange.into());
            }
            self.starts[offset / 64] |= 1_u64 << (offset % 64);
            self.words += extent / 8;
        }
        Ok(())
    }
}

impl<'a> ObservationHeap<'a> {
    #[cfg(test)]
    pub fn new(
        nursery: &'a [u64],
        statics: &'a StaticRegion,
        descriptors: impl IntoIterator<Item = Arc<ObjectDescriptor>>,
        constructors: &'a BTreeMap<usize, ConstructorObservation>,
    ) -> Result<Self, ObservationFailure> {
        Self::build(
            nursery,
            vec![statics],
            descriptors,
            Some(constructors),
            None,
        )
    }

    pub(super) fn new_with_registry(
        nursery: &'a [u64],
        statics: Ref<'a, tidepool_heap::static_region::StaticRegionCatalog>,
        registry: &'a BTreeMap<usize, DescriptorMetadata>,
        old_space: Option<&'a dyn tidepool_heap::descriptor_region::DescriptorOldSpace>,
        external_owner: &'a crate::machine_state::MachineState,
    ) -> Result<Self, ObservationFailure> {
        let descriptors = DescriptorSource::Registry(registry);
        let mut index = NurseryIndex::default();
        index.update(nursery, external_owner.gc_generation(), &descriptors)?;
        Ok(Self {
            static_metrics: tidepool_heap::static_region::StaticLookupMetrics::new("observer"),
            nursery,
            statics: StaticRegions::Borrowed(statics),
            old_space,
            descriptors,
            starts: Cow::Owned(index.starts),
            constructors: None,
            registry: Some(registry),
            external_owner: Some(external_owner),
        })
    }

    pub(super) fn new_with_static_catalog(
        nursery: &'a [u64],
        statics: &'a tidepool_heap::static_region::StaticRegionCatalog,
        registry: &'a BTreeMap<usize, DescriptorMetadata>,
        index: &'a mut NurseryIndex,
        old_space: Option<&'a dyn tidepool_heap::descriptor_region::DescriptorOldSpace>,
        external_owner: &'a crate::machine_state::MachineState,
    ) -> Result<Self, ObservationFailure> {
        let descriptors = DescriptorSource::Registry(registry);
        index.update(nursery, external_owner.gc_generation(), &descriptors)?;
        let starts = index.starts.as_slice();
        Ok(Self {
            static_metrics: tidepool_heap::static_region::StaticLookupMetrics::new("observer"),
            nursery,
            statics: StaticRegions::Catalog(statics),
            old_space,
            descriptors,
            starts: Cow::Borrowed(starts),
            constructors: None,
            registry: Some(registry),
            external_owner: Some(external_owner),
        })
    }

    #[cfg(test)]
    fn build(
        nursery: &'a [u64],
        statics: Vec<&'a StaticRegion>,
        descriptors: impl IntoIterator<Item = Arc<ObjectDescriptor>>,
        constructors: Option<&'a BTreeMap<usize, ConstructorObservation>>,
        registry: Option<&'a BTreeMap<usize, DescriptorMetadata>>,
    ) -> Result<Self, ObservationFailure> {
        let descriptors: BTreeMap<_, _> = descriptors
            .into_iter()
            .map(|descriptor| (descriptor.initial_header_word(), descriptor))
            .collect();
        let descriptors = DescriptorSource::Owned(descriptors);
        let mut index = NurseryIndex::default();
        index.update(nursery, 0, &descriptors)?;
        Ok(Self {
            static_metrics: tidepool_heap::static_region::StaticLookupMetrics::new("observer"),
            nursery,
            statics: StaticRegions::Owned(statics),
            old_space: None,
            descriptors,
            starts: Cow::Owned(index.starts),
            constructors,
            registry,
            external_owner: None,
        })
    }

    /// Include every initialized object, even ones referenced only by a
    /// remembered slot or by a nursery object outside the active roots.
    pub(super) fn extend_nursery_roots(&self, work: &mut Vec<usize>) {
        let base = self.nursery.as_ptr() as usize;
        for (index, bits) in self.starts.iter().enumerate() {
            let mut bits = *bits;
            while bits != 0 {
                let word = index * 64 + bits.trailing_zeros() as usize;
                work.push(base + word * std::mem::size_of::<u64>());
                bits &= bits - 1;
            }
        }
    }

    fn object(
        &self,
        encoded: usize,
    ) -> Result<(&ObjectDescriptor, *const u8, DescriptorState), ObservationFailure> {
        self.lookup_object(encoded, ObjectSearch::All)
    }

    /// Graph walkers classify statics as leaves before inspecting edges.
    /// Their remaining references must pass old-space or nursery admission.
    fn lookup_object(
        &self,
        encoded: usize,
        search: ObjectSearch,
    ) -> Result<(&ObjectDescriptor, *const u8, DescriptorState), ObservationFailure> {
        let address = untag(encoded);
        let static_hit = match search {
            ObjectSearch::All => self.statics.admit(encoded, &self.static_metrics)?,
            ObjectSearch::HeapOnly => None,
        };
        let old_pointer = if static_hit.is_some() {
            None
        } else if let Some(owner) = self.old_space {
            owner.admit(encoded)?
        } else {
            None
        };
        let available = if let Some(region) = static_hit {
            Some(
                region
                    .address_range()
                    .end
                    .checked_sub(address)
                    .ok_or(DescriptorTraceError::InvalidManagedPointer { address })?,
            )
        } else if old_pointer.is_some() {
            // Arena admission checked the full extent. Use the descriptor
            // resolved below for its bound.
            None
        } else {
            let base = self.nursery.as_ptr() as usize;
            let offset = address
                .checked_sub(base)
                .ok_or(DescriptorTraceError::InvalidManagedPointer { address })?;
            if offset % 8 != 0
                || offset / 8 >= self.nursery.len()
                || self.starts[offset / 8 / 64] & (1_u64 << (offset / 8 % 64)) == 0
            {
                return Err(DescriptorTraceError::InvalidManagedPointer { address }.into());
            }
            Some(
                self.nursery
                    .len()
                    .checked_mul(std::mem::size_of::<u64>())
                    .and_then(|bytes| bytes.checked_sub(offset))
                    .ok_or(DescriptorTraceError::InvalidManagedPointer { address })?,
            )
        };
        let header = unsafe { std::ptr::read(address as *const usize) };
        let descriptor =
            self.descriptors
                .get(header & !7)
                .ok_or(DescriptorTraceError::UnknownDescriptor {
                    address: header & !7,
                })?;
        // Exact-start membership was proved by a validated immutable region,
        // retained arena, or nursery walk; all owners remain borrowed through
        // this observation.
        let available = available.unwrap_or_else(|| descriptor.allocation_extent() as usize);
        let state = unsafe { descriptor.state(address as *const u8, available)? };
        if !tag_valid(
            tag_of(encoded),
            descriptor.kind(),
            state,
            descriptor.constructor_tag(),
        ) {
            return Err(DescriptorTraceError::InvalidManagedTag {
                address,
                tag: tag_of(encoded),
            }
            .into());
        }
        Ok((descriptor, address as *const u8, state))
    }

    pub(super) fn validate_reference(&self, encoded: usize) -> Result<(), ObservationFailure> {
        self.object(encoded).map(|_| ())
    }

    /// One step of a non-moving mark over the whole heap: classify `encoded`
    /// and, for a heap object, read its managed edges without forcing
    /// anything. A static reference names its stable allocation start and is
    /// not traced into: a static object reaches
    /// only its own program's statics and bytes. A boxed array's elements
    /// come from the machine's external-payload view; a bytes payload has
    /// no managed edges. Null edges are dropped.
    pub(super) fn trace_step(
        &self,
        encoded: usize,
        visit: impl FnMut(usize),
    ) -> Result<Traced, ObservationFailure> {
        if let Some(region) = self.statics.admit(encoded, &self.static_metrics)? {
            return Ok(Traced::Static {
                region_start: region.address_range().start,
            });
        }
        let (descriptor, object, _) = self.lookup_object(encoded, ObjectSearch::HeapOnly)?;
        let header = descriptor.initial_header_word();
        self.visit_managed_edges(descriptor, object, visit)?;
        Ok(Traced::Object { header })
    }

    /// A parcel discovers only objects the copier will retain. Updated
    /// thunks contribute their target, never their obsolete code/captures.
    pub(super) fn trace_parcel_step(
        &self,
        encoded: usize,
        children: &mut Vec<usize>,
        literals: &mut super::static_bytes::LiteralAllocations,
    ) -> Result<ParcelTraceStep, super::ExecutionError> {
        let integrity =
            |error| super::ExecutionError::Observation(ObservationFailure::Integrity(error));
        if let Some(region) = self
            .statics
            .admit(encoded, &self.static_metrics)
            .map_err(integrity)?
        {
            return Ok(ParcelTraceStep::Static {
                region_start: region.address_range().start,
            });
        }
        let (descriptor, object, state) = self.lookup_object(encoded, ObjectSearch::HeapOnly)?;
        match state {
            DescriptorState::Updated => {
                // SAFETY: object admission proved an exact readable start;
                // Updated state proves a thunk with its word-8 target.
                let target = unsafe {
                    object
                        .add(tidepool_heap::execution_descriptor::FORWARDING_POINTER_OFFSET)
                        .cast::<usize>()
                        .read()
                };
                return Ok(ParcelTraceStep::Updated { target });
            }
            DescriptorState::Evaluating => {
                return Err(integrity(DescriptorTraceError::EvaluatingInParcel {
                    address: object as usize,
                }))
            }
            DescriptorState::Forwarded => {
                return Err(integrity(DescriptorTraceError::ForwardedObject))
            }
            DescriptorState::Live => {}
        }
        if descriptor.kind() == ObjectKind::Continuation {
            return Err(integrity(DescriptorTraceError::ContinuationInParcel {
                address: object as usize,
            }));
        }
        self.visit_managed_edges(descriptor, object, |child| children.push(child))?;
        // External wrappers carry their own relocated payload. Only live
        // value fields carry scalar Addr# storage across a heap copy.
        if descriptor.external_kind().is_none() {
            for field in descriptor.payload().fields() {
                if field.rep() != RuntimeRep::Address {
                    continue;
                }
                let offset = descriptor.payload_base() as usize + field.offset() as usize;
                let word = read_object(object, descriptor, offset, field.size() as usize)?;
                if word != 0 {
                    // A byte-array address is a scalar in its sender. The
                    // copier can relocate a managed wrapper, but this field
                    // carries no reference to bind it to the relocated bytes.
                    self.external_owner
                        .and_then(|owner| {
                            owner.resolve_literal_bytes(|pool| pool.retain_address(word, literals))
                        })
                        .ok_or(super::ExecutionError::NonTransferableAddress)?;
                }
            }
        }
        Ok(ParcelTraceStep::Object {
            header: descriptor.initial_header_word(),
            bytes: descriptor.allocation_extent() as usize,
        })
    }

    fn visit_managed_edges(
        &self,
        descriptor: &ObjectDescriptor,
        object: *const u8,
        mut visit: impl FnMut(usize),
    ) -> Result<(), ObservationFailure> {
        let mut edge = |word: usize| {
            if word != 0 {
                visit(word);
            }
        };
        match descriptor.external_kind() {
            Some(ExternalStorageKind::BoxedArray) => {
                let owner = self
                    .external_owner
                    .ok_or(ObservationFailure::Unobservable(descriptor.kind()))?;
                let handle = unsafe {
                    descriptor.external_payload_slot(
                        object.cast_mut(),
                        descriptor.allocation_extent() as usize,
                    )?
                };
                let published = unsafe { handle.read() };
                if !published.is_null() {
                    let slots = owner
                        .slots(published, ExternalStorageKind::BoxedArray)
                        .map_err(external_observation_error)?;
                    for slot in slots {
                        edge(unsafe { slot.read() } as usize);
                    }
                }
            }
            Some(_) => {}
            None => unsafe {
                descriptor.for_each_trace_slot(
                    object.cast_mut(),
                    descriptor.allocation_extent() as usize,
                    |slot| edge(slot.read() as usize),
                )?;
            },
        }
        Ok(())
    }
}

/// What one mark step found: a reference into an installed program's static
/// image, or a heap object with its descriptor header. Managed edges flow
/// directly to the visitor.
pub(super) enum Traced {
    Static { region_start: usize },
    Object { header: usize },
}

pub(super) enum ParcelTraceStep {
    Static { region_start: usize },
    Updated { target: usize },
    Object { header: usize, bytes: usize },
}

impl ObservationHeap<'_> {
    /// Read exactly one constructor descriptor without forcing any child.
    ///
    /// The returned seeds own copied field words, so the caller may root and
    /// promote them only after this heap borrow has ended.  This is the
    /// prepared-machine boundary for opaque continuation fields; recursive
    /// host materialization belongs to the legacy observer instead.
    pub(super) fn inspect_constructor(
        &self,
        mut seed: ObservationSeed,
    ) -> Result<(tidepool_repr::DataConId, Vec<ObservationSeed>), ObservationFailure> {
        if !matches!(seed.rep, RuntimeRep::LiftedRef | RuntimeRep::UnliftedRef) {
            return Err(ObservationFailure::Representation(seed.rep));
        }
        let mut visited = std::collections::HashSet::new();
        loop {
            let (descriptor, object, state) = self.object(seed.word)?;
            if state == DescriptorState::Updated {
                check_indirection(&mut visited, seed.word)?;
                seed.word = read_object(
                    object,
                    descriptor,
                    tidepool_heap::execution_descriptor::FORWARDING_POINTER_OFFSET,
                    std::mem::size_of::<usize>(),
                )?;
                continue;
            }
            // Refusal stays here: every caller of `inspect_constructor`
            // (`inspect_outer`'s Union-layer unpack in `park_suspension`, and
            // the pattern-bind tuple projection in `fields`) asks to peel
            // exactly one `Con` layer off a settled value whose SHAPE it
            // already knows -- a bare `Function`/`Pap` at this position is a
            // genuine observation-contract violation, not an opaque payload
            // to carry through. `expand`'s per-field walk (used once the
            // fields themselves are observed) is where a closure a few
            // layers down is expected and gets the sentinel instead.
            if descriptor.kind() != ObjectKind::Constructor {
                return Err(ObservationFailure::Unobservable(descriptor.kind()));
            }
            return self.constructor_fields(descriptor, object);
        }
    }

    /// Non-forcing check for `PreparedMachine::install_program`'s
    /// `required_evaluated` import re-verification: does this reference,
    /// after following any already-settled thunk indirection, resolve to a
    /// value already in weak head normal form?
    ///
    /// "Evaluated" here means what the projection means when it declares a
    /// global `required_evaluated` (`bridge/haskell/src/Tidepool/ExecutionProjection.hs`,
    /// `importedEntry`): a re-entrant function (`LFReEntrant`), a constructor
    /// (`LFCon`) or an unlifted value is evaluated; a thunk (`LFThunk`) is not.
    /// So a function or PAP object satisfies the check exactly as a
    /// constructor does -- a function-typed retained binding is a routine
    /// import -- while an unforced or actively-forcing thunk answers `false`
    /// (not an error). Never forces anything and never walks fields.
    pub(super) fn resolves_to_whnf_value(
        &self,
        encoded: usize,
    ) -> Result<bool, ObservationFailure> {
        let mut word = encoded;
        let mut visited = std::collections::HashSet::new();
        loop {
            let (descriptor, object, state) = self.object(word)?;
            if state == DescriptorState::Updated {
                check_indirection(&mut visited, word)?;
                word = read_object(
                    object,
                    descriptor,
                    tidepool_heap::execution_descriptor::FORWARDING_POINTER_OFFSET,
                    std::mem::size_of::<usize>(),
                )?;
                continue;
            }
            if state == DescriptorState::Evaluating {
                return Ok(false);
            }
            return Ok(matches!(
                descriptor.kind(),
                ObjectKind::Constructor | ObjectKind::Function | ObjectKind::Pap
            ));
        }
    }

    /// Result storage is already registered as roots by the invocation owner.
    /// No forcing, native call, or collection occurs anywhere in this traversal.
    #[cfg(test)]
    pub fn observe_results(
        &self,
        words: &[u64],
        reps: &[RuntimeRep],
        layout: &StorageLayout,
        budget: usize,
    ) -> Result<Vec<HaskellValue>, ObservationFailure> {
        self.observe_results_under(
            words,
            reps,
            layout,
            budget,
            crate::observation::BudgetPolicy::Complete,
        )
    }

    /// [`Self::observe_results`] under
    /// [`crate::observation::BudgetPolicy::Bounded`]: an exhausted budget cuts
    /// the walk and marks the cut instead of failing the whole observation.
    #[cfg(test)]
    pub fn observe_results_bounded(
        &self,
        words: &[u64],
        reps: &[RuntimeRep],
        layout: &StorageLayout,
        budget: usize,
    ) -> Result<Vec<HaskellValue>, ObservationFailure> {
        self.observe_results_under(
            words,
            reps,
            layout,
            budget,
            crate::observation::BudgetPolicy::Bounded,
        )
    }

    #[cfg(test)]
    fn observe_results_under(
        &self,
        words: &[u64],
        reps: &[RuntimeRep],
        layout: &StorageLayout,
        budget: usize,
        policy: crate::observation::BudgetPolicy,
    ) -> Result<Vec<HaskellValue>, ObservationFailure> {
        let mut budget = ObservationBudget {
            remaining: budget,
            limit: budget,
        };
        let mut results = Vec::new();
        for seed in snapshot_results(words, reps, layout)? {
            let value = recursion::try_expand_and_collapse::<
                ObservationFrame<recursion::PartiallyApplied>,
                _,
                _,
                _,
            >(
                seed,
                |seed| self.expand(seed, &mut budget, policy),
                |frame| match frame {
                    ObservationFrame::Leaf(value) => Ok(value),
                    ObservationFrame::Constructor(identity, fields) => {
                        let mut fields = fields;
                        fields.reverse();
                        Ok(HaskellValue::Con(identity, fields))
                    }
                },
            )?;
            results.push(value);
        }
        Ok(results)
    }

    /// One expansion step of the ONE heap reader, under `policy`.
    ///
    /// `Complete` is the historical contract: an exhausted budget is an error
    /// and nothing partial is produced. `Bounded` instead stops at the point
    /// the budget runs out and returns
    /// [`crate::observation::oversize_cut`] in place of the subtree it did not
    /// read — the caller then holds a SELECTION, and
    /// [`crate::observation::contains_oversize_sentinel`] tells it so. Either
    /// way this is a read: it copies payload bytes out, follows managed edges,
    /// and neither retains nor moves a heap object.
    pub(super) fn expand(
        &self,
        mut seed: ObservationSeed,
        budget: &mut ObservationBudget,
        policy: crate::observation::BudgetPolicy,
    ) -> Result<ObservationFrame<ObservationSeed>, ObservationFailure> {
        // An exhausted budget under `Bounded`: cut here. `exhaust` keeps the
        // budget at zero so every sibling still on the worklist cuts as well,
        // which is what bounds the rest of the walk.
        macro_rules! spent {
            () => {{
                if !policy.cuts() {
                    return Err(budget.exceeded());
                }
                budget.exhaust();
                return Ok(ObservationFrame::Leaf(crate::observation::oversize_cut()));
            }};
        }
        // A byte/Text leaf the budget cannot finish copying stays a
        // (truncated) literal instead of `spent!`'s `Con` sentinel: a `Con`
        // does not typecheck where a literal is structurally required --
        // concretely, `Text`'s own backing `ByteArray#` field -- and a single
        // string too large to finish copying is exactly one leaf, never a
        // constructor, so cutting it must not change its shape. Both sites
        // below inline this rather than sharing a macro, since one can bound
        // its copy to the kept prefix and the other cannot (no partial-read
        // primitive over external byte storage).
        loop {
            if budget.remaining == 0 {
                spent!();
            }
            budget.remaining -= 1;

            match seed.rep {
                RuntimeRep::Void => {
                    return Err(ObservationFailure::Representation(RuntimeRep::Void))
                }
                RuntimeRep::Address => {
                    if seed.word == 0 {
                        return Err(ObservationFailure::Address {
                            origin: AddressOrigin::Null,
                        });
                    }
                    let unauthenticated = || ObservationFailure::Address {
                        origin: AddressOrigin::Unauthenticated,
                    };
                    let owner = self.external_owner.ok_or_else(unauthenticated)?;
                    let length = owner
                        .resolve_literal_bytes(|pool| {
                            pool.logical_suffix(seed.word).map(<[u8]>::len)
                        })
                        .ok_or_else(unauthenticated)?;
                    if budget.charge_bytes(length).is_err() {
                        if !policy.cuts() {
                            return Err(budget.exceeded());
                        }
                        let remaining = budget.remaining;
                        budget.exhaust();
                        // Only the kept prefix (plus the marker) is copied --
                        // never the whole oversize value -- by truncating
                        // inside the same borrow that reads it.
                        let truncated = owner
                            .resolve_literal_bytes(|pool| {
                                pool.logical_suffix(seed.word).map(|full| {
                                    crate::observation::truncate_oversize_bytes(full, remaining)
                                })
                            })
                            .ok_or_else(unauthenticated)?;
                        return Ok(ObservationFrame::Leaf(HaskellValue::Lit(
                            Literal::LitString(truncated),
                        )));
                    }
                    let bytes = owner
                        .resolve_literal_bytes(|pool| {
                            pool.logical_suffix(seed.word).map(<[u8]>::to_vec)
                        })
                        .ok_or_else(unauthenticated)?;
                    return Ok(ObservationFrame::Leaf(HaskellValue::Lit(
                        Literal::LitString(bytes),
                    )));
                }
                RuntimeRep::Int(bits) => {
                    return Ok(ObservationFrame::Leaf(HaskellValue::Lit(Literal::LitInt(
                        signed_value(seed.word, bits)?,
                    ))))
                }
                RuntimeRep::Word(bits) => {
                    return Ok(ObservationFrame::Leaf(HaskellValue::Lit(Literal::LitWord(
                        unsigned_value(seed.word, bits)?,
                    ))))
                }
                RuntimeRep::Float(32) => {
                    return Ok(ObservationFrame::Leaf(HaskellValue::Lit(
                        Literal::LitFloat((seed.word as u32).into()),
                    )))
                }
                RuntimeRep::Float(64) => {
                    return Ok(ObservationFrame::Leaf(HaskellValue::Lit(
                        Literal::LitDouble(seed.word as u64),
                    )))
                }
                RuntimeRep::Float(bits) => {
                    return Err(ObservationFailure::Representation(RuntimeRep::Float(bits)))
                }
                RuntimeRep::LiftedRef | RuntimeRep::UnliftedRef => {
                    let (descriptor, object, state) = self.object(seed.word)?;
                    if state == DescriptorState::Updated {
                        seed.word = read_object(
                            object,
                            descriptor,
                            tidepool_heap::execution_descriptor::FORWARDING_POINTER_OFFSET,
                            std::mem::size_of::<usize>(),
                        )?;
                        continue;
                    }
                    match descriptor.kind() {
                        ObjectKind::Constructor => {
                            let (identity, mut fields) =
                                self.constructor_fields(descriptor, object)?;
                            // `recursion` visits frame children through a LIFO worklist.
                            // Keep the logical source order in the final value while
                            // presenting the first child to that worklist first.
                            fields.reverse();
                            return Ok(ObservationFrame::Constructor(identity, fields));
                        }
                        ObjectKind::External(ExternalStorageKind::Bytes) => {
                            let owner = self
                                .external_owner
                                .ok_or(ObservationFailure::Unobservable(descriptor.kind()))?;
                            let handle = unsafe {
                                descriptor.external_payload_slot(
                                    object.cast_mut(),
                                    descriptor.allocation_extent() as usize,
                                )?
                            };
                            let published = unsafe { handle.read() };
                            let view = owner
                                .external_active_view(published, ExternalStorageKind::Bytes)
                                .map_err(external_observation_error)?;
                            // A `Text` is `Text ByteArray# off len`: a small
                            // slice of a large value shares the WHOLE backing
                            // array, and materializing it copies all of it. So
                            // this is the charge a bounded view most often
                            // cannot afford, and the cut lands here.
                            if budget.charge_bytes(view.logical_len).is_err() {
                                if !policy.cuts() {
                                    return Err(budget.exceeded());
                                }
                                let remaining = budget.remaining;
                                budget.exhaust();
                                // No partial-read primitive over external byte
                                // storage: the full payload is copied and then
                                // cut down to what the budget can afford.
                                let bytes = owner
                                    .copy_external_bytes(published)
                                    .map_err(external_observation_error)?;
                                let truncated =
                                    crate::observation::truncate_oversize_bytes(&bytes, remaining);
                                return Ok(ObservationFrame::Leaf(HaskellValue::Lit(
                                    Literal::LitByteArray(truncated),
                                )));
                            }
                            let bytes = owner
                                .copy_external_bytes(published)
                                .map_err(external_observation_error)?;
                            return Ok(ObservationFrame::Leaf(HaskellValue::Lit(
                                Literal::LitByteArray(bytes),
                            )));
                        }
                        // `SmallArray#`/`Array#` observe as `DataConId(0)` over
                        // the elements; the wrapping constructor carries the
                        // type context.
                        ObjectKind::External(ExternalStorageKind::BoxedArray) => {
                            let owner = self
                                .external_owner
                                .ok_or(ObservationFailure::Unobservable(descriptor.kind()))?;
                            let handle = unsafe {
                                descriptor.external_payload_slot(
                                    object.cast_mut(),
                                    descriptor.allocation_extent() as usize,
                                )?
                            };
                            let published = unsafe { handle.read() };
                            let view = owner
                                .external_active_view(published, ExternalStorageKind::BoxedArray)
                                .map_err(external_observation_error)?;
                            let mut elements = Vec::new();
                            elements.try_reserve_exact(view.logical_len).map_err(|_| {
                                ObservationFailure::Integrity(
                                    DescriptorTraceError::MetadataAllocation,
                                )
                            })?;
                            // Reverse order for the LIFO worklist, as for
                            // constructor fields above.
                            for index in (0..view.logical_len).rev() {
                                // SAFETY: the active view authenticated the
                                // full slot span of `logical_len` elements.
                                let word =
                                    unsafe { published.add(8).cast::<*mut u8>().add(index).read() }
                                        as usize;
                                elements.push(ObservationSeed {
                                    word,
                                    rep: RuntimeRep::LiftedRef,
                                });
                            }
                            return Ok(ObservationFrame::Constructor(
                                tidepool_repr::DataConId(0),
                                elements,
                            ));
                        }
                        // A function, PAP, or (post-force, still-callable)
                        // function-typed object has no data `HaskellValue`
                        // representation. `crate::observation::CLOSURE_SENTINEL`
                        // is the reserved placeholder for this case. Using it
                        // lets a request/result value
                        // that carries a closure at any depth (the
                        // self-harness's `withHandler`/green-thread/`after`
                        // payloads) observe successfully; the real callable
                        // stays live in the JIT heap and is applied by
                        // reference through its handle, never through the
                        // materialized observation. `Continuation` and a post-force
                        // `Thunk` remain refused below: those shapes indicate
                        // a genuine observation-contract violation, not an
                        // opaque-but-legitimate payload.
                        ObjectKind::Function | ObjectKind::Pap => {
                            return Ok(ObservationFrame::Leaf(HaskellValue::Con(
                                crate::observation::CLOSURE_SENTINEL,
                                Vec::new(),
                            )));
                        }
                        kind => return Err(ObservationFailure::Unobservable(kind)),
                    }
                }
            }
        }
    }

    fn constructor_fields(
        &self,
        descriptor: &ObjectDescriptor,
        object: *const u8,
    ) -> Result<(tidepool_repr::DataConId, Vec<ObservationSeed>), ObservationFailure> {
        let observation = self
            .registry
            .and_then(|registry| registry.get(&descriptor.initial_header_word()))
            .and_then(|metadata| match &metadata.meaning {
                DescriptorMeaning::Constructor(observation) => Some(observation),
                DescriptorMeaning::Callable { .. }
                | DescriptorMeaning::Pap
                | DescriptorMeaning::External => None,
            })
            .or_else(|| {
                self.constructors
                    .and_then(|constructors| constructors.get(&descriptor.initial_header_word()))
            })
            .ok_or(ObservationFailure::Integrity(
                DescriptorTraceError::InvalidRange,
            ))?;
        let logical = descriptor.payload().logical_to_stored();
        if logical.len() != observation.fields.len() {
            return Err(ObservationFailure::Integrity(
                DescriptorTraceError::InvalidRange,
            ));
        }
        let mut fields = Vec::new();
        fields
            .try_reserve(observation.fields.len())
            .map_err(|_| ObservationFailure::Integrity(DescriptorTraceError::MetadataAllocation))?;
        for (index, rep) in observation.fields.iter().copied().enumerate() {
            let Some(logical_field) = descriptor.logical_field(index) else {
                return Err(ObservationFailure::Integrity(
                    DescriptorTraceError::InvalidRange,
                ));
            };
            let tidepool_heap::execution_descriptor::DescriptorLogicalField::Stored {
                storage: field,
                object_offset,
            } = logical_field
            else {
                if rep == RuntimeRep::Void {
                    continue;
                }
                return Err(ObservationFailure::Integrity(
                    DescriptorTraceError::InvalidRange,
                ));
            };
            if field.rep() != rep {
                return Err(ObservationFailure::Integrity(
                    DescriptorTraceError::InvalidRange,
                ));
            }
            let word = read_object(
                object,
                descriptor,
                object_offset as usize,
                field.size() as usize,
            )?;
            fields.push(ObservationSeed { word, rep });
        }
        Ok((observation.identity, fields))
    }
}

pub(super) fn snapshot_results(
    words: &[u64],
    reps: &[RuntimeRep],
    layout: &StorageLayout,
) -> Result<Vec<ObservationSeed>, ObservationFailure> {
    if reps.len() != layout.logical_to_stored().len() {
        return Err(ObservationFailure::Integrity(
            DescriptorTraceError::InvalidRange,
        ));
    }
    let mut seeds = Vec::new();
    seeds
        .try_reserve_exact(reps.len())
        .map_err(|_| ObservationFailure::Integrity(DescriptorTraceError::MetadataAllocation))?;
    for (logical_index, rep) in reps.iter().copied().enumerate() {
        let Some(stored_index) = layout.logical_to_stored()[logical_index] else {
            continue;
        };
        let Some(field) = layout.fields().get(stored_index as usize) else {
            return Err(ObservationFailure::Integrity(
                DescriptorTraceError::InvalidRange,
            ));
        };
        if field.rep() != rep {
            return Err(ObservationFailure::Integrity(
                DescriptorTraceError::InvalidRange,
            ));
        }
        seeds.push(ObservationSeed {
            word: read_words(words, field.offset() as usize, field.size() as usize)?,
            rep,
        });
    }
    Ok(seeds)
}

pub(super) fn read_words(
    words: &[u64],
    offset: usize,
    size: usize,
) -> Result<usize, ObservationFailure> {
    let bytes = words.len().checked_mul(std::mem::size_of::<u64>()).ok_or(
        ObservationFailure::Integrity(DescriptorTraceError::InvalidRange),
    )?;
    let end = offset
        .checked_add(size)
        .ok_or(ObservationFailure::Integrity(
            DescriptorTraceError::InvalidRange,
        ))?;
    if size > std::mem::size_of::<usize>() || end > bytes {
        return Err(ObservationFailure::Integrity(
            DescriptorTraceError::InvalidRange,
        ));
    }
    let mut encoded = [0_u8; std::mem::size_of::<usize>()];
    let source =
        unsafe { std::slice::from_raw_parts(words.as_ptr().cast::<u8>().add(offset), size) };
    encoded[..size].copy_from_slice(source);
    Ok(usize::from_ne_bytes(encoded))
}

fn read_object(
    object: *const u8,
    descriptor: &ObjectDescriptor,
    offset: usize,
    size: usize,
) -> Result<usize, ObservationFailure> {
    let end = offset
        .checked_add(size)
        .ok_or(ObservationFailure::Integrity(
            DescriptorTraceError::InvalidRange,
        ))?;
    if size > std::mem::size_of::<usize>() || end > descriptor.allocation_extent() as usize {
        return Err(ObservationFailure::Integrity(
            DescriptorTraceError::InvalidRange,
        ));
    }
    let mut encoded = [0_u8; std::mem::size_of::<usize>()];
    let source = unsafe { std::slice::from_raw_parts(object.add(offset), size) };
    encoded[..size].copy_from_slice(source);
    Ok(usize::from_ne_bytes(encoded))
}

fn unsigned_value(value: usize, bits: u8) -> Result<u64, ObservationFailure> {
    if !matches!(bits, 8 | 16 | 32 | 64) {
        return Err(ObservationFailure::Representation(RuntimeRep::Word(bits)));
    }
    let mask = if bits == 64 {
        u64::MAX
    } else {
        (1_u64 << bits) - 1
    };
    Ok((value as u64) & mask)
}

fn signed_value(value: usize, bits: u8) -> Result<i64, ObservationFailure> {
    if !matches!(bits, 8 | 16 | 32 | 64) {
        return Err(ObservationFailure::Representation(RuntimeRep::Int(bits)));
    }
    let unsigned = unsigned_value(value, bits)?;
    if bits == 64 {
        return Ok(unsigned as i64);
    }
    let shift = 64 - u32::from(bits);
    Ok(((unsigned << shift) as i64) >> shift)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::descriptor_bridge::{marshal_descriptor_object, DescriptorValue};
    use std::sync::Arc;
    use tidepool_heap::execution_descriptor::ObjectDescriptor;
    use tidepool_heap::static_region::StaticImage;
    use tidepool_repr::execution_schema::{
        Architecture, Endianness, RuntimeRep, StorageLayout, TargetDescriptor,
    };
    use tidepool_repr::DataConId;

    fn target() -> TargetDescriptor {
        TargetDescriptor {
            architecture: Architecture::X86_64,
            endianness: Endianness::Little,
            pointer_width: 64,
            word_width: 64,
            abi: "sysv64".into(),
            features: vec![],
        }
    }

    fn statics() -> StaticRegion {
        StaticImage::new(
            vec![],
            vec![],
            BTreeMap::new(),
            Vec::<Arc<ObjectDescriptor>>::new(),
        )
        .unwrap()
        .instantiate()
        .unwrap()
    }

    fn words(bytes: &[u8]) -> Vec<u64> {
        let mut words = vec![0_u64; bytes.len().div_ceil(8)];
        for (index, byte) in bytes.iter().copied().enumerate() {
            words[index / 8] |= u64::from(byte) << (index % 8 * 8);
        }
        words
    }

    fn constructor_chain(
        depth: usize,
        cycle: bool,
    ) -> (
        Vec<u64>,
        Vec<Arc<ObjectDescriptor>>,
        BTreeMap<usize, ConstructorObservation>,
        usize,
    ) {
        let parent_layout = StorageLayout::for_reps(&target(), &[RuntimeRep::LiftedRef]).unwrap();
        let leaf_layout = StorageLayout::for_reps(&target(), &[RuntimeRep::Int(8)]).unwrap();
        let parent = Arc::new(ObjectDescriptor::constructor(1, parent_layout, None).unwrap());
        let leaf = Arc::new(ObjectDescriptor::constructor(1, leaf_layout, None).unwrap());
        let mut nursery = vec![0_u64; (depth + 1) * 2];
        for index in 0..depth {
            let object = unsafe { nursery.as_mut_ptr().add(index * 2).cast::<u8>() };
            unsafe { parent.initialize_header(object) };
            let child = if cycle && index + 1 == depth {
                nursery.as_ptr() as usize | usize::from(parent.tag())
            } else {
                nursery.as_ptr().wrapping_add((index + 1) * 2) as usize | usize::from(parent.tag())
            };
            nursery[index * 2 + 1] = child as u64;
        }
        let object = unsafe { nursery.as_mut_ptr().add(depth * 2).cast::<u8>() };
        unsafe {
            leaf.initialize_header(object);
            object.add(leaf.payload_base() as usize).write(42);
        }
        let constructors = BTreeMap::from([
            (
                parent.initial_header_word(),
                ConstructorObservation {
                    identity: DataConId(10),
                    fields: vec![RuntimeRep::LiftedRef],
                },
            ),
            (
                leaf.initial_header_word(),
                ConstructorObservation {
                    identity: DataConId(20),
                    fields: vec![RuntimeRep::Int(8)],
                },
            ),
        ]);
        (nursery, vec![parent, leaf], constructors, depth)
    }

    #[test]
    fn repeated_forcing_views_reuse_the_active_start_index() {
        let (nursery, layouts, mut constructors, _) = constructor_chain(256, false);
        let registry = layouts
            .into_iter()
            .map(|descriptor| {
                let header = descriptor.initial_header_word();
                let meaning = DescriptorMeaning::Constructor(constructors.remove(&header).unwrap());
                (
                    header,
                    DescriptorMetadata {
                        descriptor,
                        meaning,
                    },
                )
            })
            .collect();
        let statics = tidepool_heap::static_region::StaticRegionCatalog::new();
        let machine = crate::machine_state::MachineState::new();
        let mut index = NurseryIndex::default();
        for words in [2, 64, 128, nursery.len(), nursery.len()] {
            let prefix = &nursery[..words];
            let heap = ObservationHeap::new_with_static_catalog(
                prefix, &statics, &registry, &mut index, None, &machine,
            )
            .unwrap();
            let last = prefix.as_ptr().wrapping_add(words - 2) as usize;
            heap.validate_reference(last | 1).unwrap();
            assert!(heap.validate_reference((last + 8) | 1).is_err());
            let borrowed = heap.starts.as_ptr();
            drop(heap);
            assert_eq!(
                borrowed,
                index.starts.as_ptr(),
                "copied the entire nursery index for a single read"
            );
        }

        // A semispace can be reused at the same address with a different
        // allocation map. The old generation must never certify these words.
        let mut nursery = nursery;
        nursery[0] = 0;
        machine.bump_gc_generation();
        assert!(matches!(
            ObservationHeap::new_with_static_catalog(
                &nursery, &statics, &registry, &mut index, None, &machine
            ),
            Err(ObservationFailure::Integrity(
                DescriptorTraceError::UnknownDescriptor { address: 0 }
            ))
        ));
    }

    #[test]
    fn address_observation_authenticates_all_pools_and_charges_copied_bytes() {
        let storage: Arc<[u8]> = Arc::from(&b"ab\0tail\0"[..]);
        let address = storage.as_ptr() as usize;
        let pool = super::super::static_bytes::PinnedBytes::from_storage([storage]);
        let owner = crate::machine_state::MachineState::new();
        owner.absorb_interned_bytes(super::super::static_bytes::PinnedBytes::empty().allocations());
        owner.absorb_interned_bytes(pool.allocations());
        let statics = statics();
        let constructors = BTreeMap::new();
        let mut heap = ObservationHeap::new(&[], &statics, [], &constructors).unwrap();
        heap.external_owner = Some(&owner);
        let reps = [RuntimeRep::Address];
        let layout = StorageLayout::for_reps(&target(), &reps).unwrap();
        for offset in [0, 2, 7] {
            let expected = &b"ab\0tail"[offset..];
            let values = heap
                .observe_results(
                    &[(address + offset) as u64],
                    &reps,
                    &layout,
                    1 + expected.len(),
                )
                .unwrap();
            assert!(
                matches!(&values[0], HaskellValue::Lit(Literal::LitString(bytes)) if bytes == expected)
            );
            assert!(matches!(
                heap.observe_results(&[(address + offset) as u64], &reps, &layout, expected.len()),
                Err(ObservationFailure::BudgetExceeded { .. })
            ));
        }
        let unowned = Box::new([b'x']);
        for unknown in [address + 8, unowned.as_ptr() as usize, usize::MAX] {
            assert!(matches!(
                heap.observe_results(&[unknown as u64], &reps, &layout, 100),
                Err(ObservationFailure::Address {
                    origin: AddressOrigin::Unauthenticated
                })
            ));
        }
    }

    #[test]
    fn observes_zero_multiple_void_and_sized_scalars_in_source_order() {
        let statics = statics();
        let reps = vec![
            RuntimeRep::Void,
            RuntimeRep::Int(8),
            RuntimeRep::Word(16),
            RuntimeRep::Float(32),
            RuntimeRep::Float(64),
        ];
        let layout = StorageLayout::for_reps(&target(), &reps).unwrap();
        let mut bytes = vec![0_u8; layout.payload_size() as usize];
        bytes[0] = 0xff;
        bytes[2..4].copy_from_slice(&0x1234_u16.to_ne_bytes());
        bytes[4..8].copy_from_slice(&0x7fc0_0001_u32.to_ne_bytes());
        bytes[8..16].copy_from_slice(&0x7ff8_0000_0000_0001_u64.to_ne_bytes());
        let words = words(&bytes);
        let constructors = BTreeMap::new();
        let heap = ObservationHeap::new(
            &[],
            &statics,
            Vec::<Arc<ObjectDescriptor>>::new(),
            &constructors,
        )
        .unwrap();
        let result = heap.observe_results(&words, &reps, &layout, 4).unwrap();
        assert_eq!(result.len(), 4);
        assert!(matches!(
            &result[0],
            HaskellValue::Lit(Literal::LitInt(value)) if *value == -1
        ));
        assert!(matches!(
            &result[1],
            HaskellValue::Lit(Literal::LitWord(value)) if *value == 0x1234
        ));
        assert!(matches!(
            &result[2],
            HaskellValue::Lit(Literal::LitFloat(value)) if *value == 0x7fc0_0001
        ));
        assert!(matches!(
            &result[3],
            HaskellValue::Lit(Literal::LitDouble(value)) if *value == 0x7ff8_0000_0000_0001
        ));

        let empty = StorageLayout::for_reps(&target(), &[]).unwrap();
        assert!(heap
            .observe_results(&[], &[], &empty, 0)
            .unwrap()
            .is_empty());
        let limited = heap.observe_results(&words, &reps, &layout, 1);
        assert!(matches!(
            limited,
            Err(ObservationFailure::BudgetExceeded { limit: 1 })
        ));
    }

    #[test]
    fn observes_marshaled_constructor_with_interior_void_and_mixed_fields() {
        let reps = vec![
            RuntimeRep::Int(8),
            RuntimeRep::Void,
            RuntimeRep::Word(16),
            RuntimeRep::Float(32),
            RuntimeRep::Void,
            RuntimeRep::Float(64),
        ];
        let descriptor = Arc::new(
            ObjectDescriptor::constructor(
                1,
                StorageLayout::for_reps(&target(), &reps).unwrap(),
                None,
            )
            .unwrap(),
        );
        let values = [
            DescriptorValue::Bits(0xff_u128.to_le_bytes()),
            DescriptorValue::Void,
            DescriptorValue::Bits(0x1234_u128.to_le_bytes()),
            DescriptorValue::Bits(0x7fc0_0001_u128.to_le_bytes()),
            DescriptorValue::Void,
            DescriptorValue::Bits(0x7ff8_0000_0000_0001_u128.to_le_bytes()),
        ];
        let mut nursery = vec![0_u64; descriptor.allocation_extent() as usize / 8];
        unsafe {
            marshal_descriptor_object(
                nursery.as_mut_ptr().cast(),
                nursery.len() * 8,
                &descriptor,
                &values,
            )
            .unwrap();
        }
        let constructors = BTreeMap::from([(
            descriptor.initial_header_word(),
            ConstructorObservation {
                identity: DataConId(137),
                fields: reps.clone(),
            },
        )]);
        let statics = statics();
        let heap =
            ObservationHeap::new(&nursery, &statics, [Arc::clone(&descriptor)], &constructors)
                .unwrap();
        let encoded = nursery.as_ptr() as usize | usize::from(descriptor.tag());
        let result_layout = StorageLayout::for_reps(&target(), &[RuntimeRep::LiftedRef]).unwrap();
        let result = heap
            .observe_results(
                &[encoded as u64],
                &[RuntimeRep::LiftedRef],
                &result_layout,
                16,
            )
            .unwrap();
        let [HaskellValue::Con(identity, fields)] = result.as_slice() else {
            panic!("marshaled constructor must materialize as a constructor");
        };
        assert_eq!(*identity, DataConId(137));
        assert_eq!(fields.len(), 4);
        assert!(matches!(
            &fields[0],
            HaskellValue::Lit(Literal::LitInt(value)) if *value == -1
        ));
        assert!(matches!(
            &fields[1],
            HaskellValue::Lit(Literal::LitWord(value)) if *value == 0x1234
        ));
        assert!(matches!(
            &fields[2],
            HaskellValue::Lit(Literal::LitFloat(value)) if *value == 0x7fc0_0001
        ));
        assert!(matches!(
            &fields[3],
            HaskellValue::Lit(Literal::LitDouble(value)) if *value == 0x7ff8_0000_0000_0001
        ));

        let mut mismatched = reps;
        mismatched[1] = RuntimeRep::Int(8);
        let bad_constructors = BTreeMap::from([(
            descriptor.initial_header_word(),
            ConstructorObservation {
                identity: DataConId(137),
                fields: mismatched,
            },
        )]);
        let bad_heap =
            ObservationHeap::new(&nursery, &statics, [descriptor], &bad_constructors).unwrap();
        assert!(matches!(
            bad_heap.observe_results(
                &[encoded as u64],
                &[RuntimeRep::LiftedRef],
                &result_layout,
                16,
            ),
            Err(ObservationFailure::Integrity(
                DescriptorTraceError::InvalidRange
            ))
        ));
    }

    #[test]
    fn external_byte_observation_is_bounded_owned_and_rejects_revocation() {
        assert!(matches!(
            external_observation_error(ExternalStorageValidationError::BookkeepingAllocation),
            ObservationFailure::AllocationFailed
        ));
        let machine = crate::machine_state::MachineState::new();
        let descriptor =
            Arc::new(ObjectDescriptor::external(ExternalStorageKind::Bytes, &target()).unwrap());
        let mut nursery = vec![0_u64; descriptor.allocation_extent() as usize / 8];
        let object = nursery.as_mut_ptr().cast::<u8>();
        let payload = machine
            .allocate_external_storage(ExternalStorageKind::Bytes, 3)
            .unwrap();
        machine.store_external_bytes(payload, 0, b"abc").unwrap();
        unsafe {
            descriptor.initialize_header(object);
            descriptor
                .external_payload_slot(object, descriptor.allocation_extent() as usize)
                .unwrap()
                .write(payload);
        }
        let static_region = statics();
        let constructors = BTreeMap::new();
        let mut heap = ObservationHeap::new(
            &nursery,
            &static_region,
            vec![descriptor.clone()],
            &constructors,
        )
        .unwrap();
        heap.external_owner = Some(&machine);
        let encoded = object as usize | usize::from(descriptor.tag());
        let reps = [RuntimeRep::UnliftedRef];
        let layout = StorageLayout::for_reps(&target(), &reps).unwrap();
        assert!(matches!(
            heap.observe_results(&[encoded as u64], &reps, &layout, 3),
            Err(ObservationFailure::BudgetExceeded { limit: 3 })
        ));
        let values = heap
            .observe_results(&[encoded as u64], &reps, &layout, 4)
            .unwrap();
        machine
            .revoke_external_payload(payload, ExternalStorageKind::Bytes)
            .unwrap();
        assert!(matches!(
            heap.observe_results(&[encoded as u64], &reps, &layout, 4),
            Err(ObservationFailure::Integrity(
                DescriptorTraceError::ExternalPayload(ExternalStorageValidationError::Revoked(_))
            ))
        ));
        drop(heap);
        let wrong_kind = machine
            .allocate_external_storage(ExternalStorageKind::BoxedArray, 3)
            .unwrap();
        unsafe {
            descriptor
                .external_payload_slot(object, descriptor.allocation_extent() as usize)
                .unwrap()
                .write(wrong_kind);
        }
        let mut heap = ObservationHeap::new(
            &nursery,
            &static_region,
            vec![descriptor.clone()],
            &constructors,
        )
        .unwrap();
        heap.external_owner = Some(&machine);
        assert!(matches!(
            heap.observe_results(&[encoded as u64], &reps, &layout, 4),
            Err(ObservationFailure::Integrity(
                DescriptorTraceError::ExternalPayload(
                    ExternalStorageValidationError::KindMismatch { .. }
                )
            ))
        ));
        drop(heap);
        drop(machine);
        drop(nursery);
        assert!(
            matches!(values.as_slice(), [HaskellValue::Lit(Literal::LitByteArray(bytes))] if bytes == b"abc")
        );
    }

    /// The budget bounds DISPLAY, not the value: where a complete walk fails
    /// outright, a bounded one keeps everything it could afford and puts the
    /// oversize cut exactly where it stopped. The part that fitted is the real
    /// value, not a stub, and the cut says the result is a selection.
    #[test]
    fn a_bounded_walk_keeps_what_it_can_afford_and_cuts_where_it_stops() {
        use crate::observation::contains_oversize_sentinel;

        let statics = statics();
        let (nursery, descriptors, constructors, depth) = constructor_chain(8, false);
        let root = nursery.as_ptr() as usize | usize::from(descriptors[0].tag());
        let reps = [RuntimeRep::LiftedRef];
        let layout = StorageLayout::for_reps(&target(), &reps).unwrap();
        let heap = ObservationHeap::new(&nursery, &statics, descriptors, &constructors).unwrap();

        // `depth` parents, the leaf constructor, and the leaf's scalar: one
        // budget unit each, as `observes_deep_constructors...` pins.
        let whole = heap
            .observe_results(&[root as u64], &reps, &layout, depth + 2)
            .unwrap();
        assert!(!contains_oversize_sentinel(&whole[0]));
        assert_eq!(whole[0].node_count(), depth + 2);

        // One unit short. The complete contract fails; nothing is produced.
        assert!(matches!(
            heap.observe_results(&[root as u64], &reps, &layout, depth + 1),
            Err(ObservationFailure::BudgetExceeded { limit }) if limit == depth + 1
        ));

        // The bounded walk produces the same chain with its last, unaffordable
        // step replaced by the cut.
        let bounded = heap
            .observe_results_bounded(&[root as u64], &reps, &layout, depth + 1)
            .unwrap();
        assert!(contains_oversize_sentinel(&bounded[0]));
        let mut node = &bounded[0];
        for _ in 0..depth {
            let HaskellValue::Con(identity, children) = node else {
                panic!("the affordable prefix must still be the real chain: {node:?}")
            };
            assert_eq!(*identity, DataConId(10));
            node = &children[0];
        }
        let HaskellValue::Con(identity, fields) = node else {
            panic!("expected the leaf constructor: {node:?}")
        };
        assert_eq!(*identity, DataConId(20));
        assert!(
            matches!(&fields[0], HaskellValue::Con(id, cut) if *id == crate::observation::OVERSIZE_SENTINEL && cut.is_empty()),
            "the cut belongs exactly where the budget ran out, got {fields:?}"
        );
    }

    /// The charge a bounded view most often cannot afford is a payload COPY,
    /// not a node count: a `Text` is `Text ByteArray# off len`, so a small
    /// window onto a large value still drags its whole backing array across.
    /// A bounded walk cuts there instead of failing.
    #[test]
    fn a_bounded_walk_cuts_a_payload_it_cannot_afford_to_copy() {
        let machine = crate::machine_state::MachineState::new();
        let descriptor =
            Arc::new(ObjectDescriptor::external(ExternalStorageKind::Bytes, &target()).unwrap());
        let mut nursery = vec![0_u64; descriptor.allocation_extent() as usize / 8];
        let object = nursery.as_mut_ptr().cast::<u8>();
        let payload = machine
            .allocate_external_storage(ExternalStorageKind::Bytes, 3)
            .unwrap();
        machine.store_external_bytes(payload, 0, b"abc").unwrap();
        unsafe {
            descriptor.initialize_header(object);
            descriptor
                .external_payload_slot(object, descriptor.allocation_extent() as usize)
                .unwrap()
                .write(payload);
        }
        let static_region = statics();
        let constructors = BTreeMap::new();
        let mut heap = ObservationHeap::new(
            &nursery,
            &static_region,
            vec![descriptor.clone()],
            &constructors,
        )
        .unwrap();
        heap.external_owner = Some(&machine);
        let encoded = object as usize | usize::from(descriptor.tag());
        let reps = [RuntimeRep::UnliftedRef];
        let layout = StorageLayout::for_reps(&target(), &reps).unwrap();

        // One node plus three payload bytes is what this costs.
        assert!(matches!(
            heap.observe_results(&[encoded as u64], &reps, &layout, 3),
            Err(ObservationFailure::BudgetExceeded { limit: 3 })
        ));
        let cut = heap
            .observe_results_bounded(&[encoded as u64], &reps, &layout, 3)
            .unwrap();
        // A byte/Text payload the budget cannot afford stays a (truncated)
        // literal instead of switching shape to the `Con` sentinel: a
        // structural site expecting a literal here (`Text`'s own backing
        // `ByteArray#` field, in particular) cannot decode a `Con` in its
        // place. With zero bytes left to spend after the one-unit node
        // charge, the truncation keeps none of the original payload.
        assert!(
            matches!(&cut[0], HaskellValue::Lit(Literal::LitByteArray(bytes)) if bytes == crate::observation::TRUNCATION_MARKER),
            "an unaffordable payload must cut to a truncated literal, not a Con sentinel: {:?}",
            cut[0]
        );
        // With the budget for it, the bounded walk reads the payload whole and
        // reports no cut at all.
        let whole = heap
            .observe_results_bounded(&[encoded as u64], &reps, &layout, 4)
            .unwrap();
        assert!(!crate::observation::contains_oversize_sentinel(&whole[0]));
        assert!(
            matches!(&whole[0], HaskellValue::Lit(Literal::LitByteArray(bytes)) if bytes == b"abc"),
            "{:?}",
            whole[0]
        );
    }

    /// The oversize cut is what tells a SELECTION from a whole value, so the
    /// scan must find it wherever a bounded walk can leave it: at the root,
    /// behind a non-`Con` sibling, and at the frontier of a spine long enough
    /// that a recursive scan would be the thing that overflows. A value with
    /// no cut must answer `false` — that is the answer that lets a caller
    /// present a result as complete.
    #[test]
    fn an_oversize_cut_is_found_at_any_depth_and_is_absent_from_a_whole_value() {
        use crate::observation::{
            contains_closure_sentinel, contains_oversize_sentinel, oversize_cut, CLOSURE_SENTINEL,
            OVERSIZE_SENTINEL,
        };

        let cut = oversize_cut();
        assert!(
            matches!(&cut, HaskellValue::Con(id, fields) if *id == OVERSIZE_SENTINEL && fields.is_empty()),
            "the cut must be a childless sentinel Con, got {cut:?}"
        );
        assert!(contains_oversize_sentinel(&cut));
        // The two reserved markers mean different things and must not answer
        // for each other.
        assert!(!contains_closure_sentinel(&cut));
        assert!(!contains_oversize_sentinel(&HaskellValue::Con(
            CLOSURE_SENTINEL,
            Vec::new()
        )));

        // A cut in the second field, past a `Lit` the scan must step over
        // rather than stop at.
        let nested = HaskellValue::Con(
            DataConId(7),
            vec![
                HaskellValue::Lit(Literal::LitInt(41)),
                HaskellValue::Con(DataConId(8), vec![oversize_cut()]),
            ],
        );
        assert!(contains_oversize_sentinel(&nested));

        // Where a bounded walk of a long list actually leaves its cut.
        let spine = |tail: HaskellValue| {
            (0..100_000).fold(tail, |rest, index| {
                HaskellValue::Con(
                    DataConId(9),
                    vec![HaskellValue::Lit(Literal::LitInt(index)), rest],
                )
            })
        };
        assert!(contains_oversize_sentinel(&spine(oversize_cut())));
        assert!(!contains_oversize_sentinel(&spine(HaskellValue::Con(
            DataConId(10),
            Vec::new()
        ))));
    }

    #[test]
    fn cyclic_indirections_reject_nonforcing_inspection() {
        let statics = statics();
        let layout = StorageLayout::for_reps(&target(), &[]).unwrap();
        let thunk = Arc::new(ObjectDescriptor::new(ObjectKind::Thunk, layout, None).unwrap());
        let mut nursery = vec![
            (thunk.initial_header_word() | DescriptorState::Updated as usize) as u64,
            0,
        ];
        nursery[1] = nursery.as_ptr() as u64;
        let constructors = BTreeMap::new();
        let heap = ObservationHeap::new(&nursery, &statics, [thunk], &constructors).unwrap();
        let word = nursery.as_ptr() as usize;
        assert!(matches!(
            heap.resolves_to_whnf_value(word),
            Err(ObservationFailure::Integrity(
                DescriptorTraceError::UpdatedCycle { .. }
            ))
        ));
        assert!(matches!(
            heap.inspect_constructor(ObservationSeed {
                word,
                rep: RuntimeRep::LiftedRef
            }),
            Err(ObservationFailure::Integrity(
                DescriptorTraceError::UpdatedCycle { .. }
            ))
        ));
    }

    #[test]
    fn updated_thunk_chase_masks_the_header_and_materializes_its_target() {
        let statics = statics();
        let thunk_layout = StorageLayout::for_reps(&target(), &[]).unwrap();
        let thunk = Arc::new(ObjectDescriptor::new(ObjectKind::Thunk, thunk_layout, None).unwrap());
        let leaf_layout = StorageLayout::for_reps(&target(), &[]).unwrap();
        let leaf = Arc::new(ObjectDescriptor::constructor(1, leaf_layout, None).unwrap());
        let mut nursery = vec![0_u64; 4];
        nursery[0] = (thunk.initial_header_word() | DescriptorState::Updated as usize) as u64;
        nursery[1] = (unsafe { nursery.as_ptr().add(2) } as usize | usize::from(leaf.tag())) as u64;
        unsafe { leaf.initialize_header(nursery.as_mut_ptr().add(2).cast()) };
        let constructors = BTreeMap::from([(
            leaf.initial_header_word(),
            ConstructorObservation {
                identity: DataConId(40),
                fields: vec![],
            },
        )]);
        let heap = ObservationHeap::new(
            &nursery,
            &statics,
            vec![Arc::clone(&thunk), Arc::clone(&leaf)],
            &constructors,
        )
        .unwrap();
        let root = nursery.as_ptr() as usize;
        let reps = [RuntimeRep::LiftedRef];
        let layout = StorageLayout::for_reps(&target(), &reps).unwrap();
        assert!(matches!(
            heap.observe_results(&[root as u64], &reps, &layout, 2),
            Ok(values) if matches!(values.as_slice(), [HaskellValue::Con(DataConId(40), fields)] if fields.is_empty())
        ));
        let (_, _, state) = heap.object(root).unwrap();
        assert_eq!(state, DescriptorState::Updated);
    }

    #[test]
    fn observes_deep_constructors_without_recursion_and_uses_owner_identity() {
        if std::env::var_os("TIDEPOOL_OBSERVE_CHILD").is_none() {
            #[allow(
                clippy::disallowed_methods,
                reason = "test fixture: re-execs this test binary itself to exercise a bounded stack, not a production launch site"
            )]
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "prepared_program::observe::tests::observes_deep_constructors_without_recursion_and_uses_owner_identity",
                    "--nocapture",
                ])
                .env("TIDEPOOL_OBSERVE_CHILD", "1")
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "child observation failed: {output:?}"
            );
            let stdout = String::from_utf8_lossy(&output.stdout);
            assert!(
                stdout.contains(
                    "observes_deep_constructors_without_recursion_and_uses_owner_identity ... ok"
                ),
                "child test did not run successfully: {stdout}"
            );
            return;
        }
        std::thread::Builder::new()
            .name("observe-deep".into())
            .stack_size(64 * 1024)
            .spawn(observe_deep_chain)
            .unwrap()
            .join()
            .unwrap();
    }

    fn observe_deep_chain() {
        let statics = statics();
        let (nursery, descriptors, constructors, depth) = constructor_chain(20_000, false);
        let root = nursery.as_ptr() as usize | usize::from(descriptors[0].tag());
        let reps = [RuntimeRep::LiftedRef];
        let layout = StorageLayout::for_reps(&target(), &reps).unwrap();
        let heap = ObservationHeap::new(&nursery, &statics, descriptors, &constructors).unwrap();
        // The chain contains `depth` parent constructors, one leaf constructor,
        // and the leaf's Int(8) payload: every constructor/scalar expansion
        // consumes one budget unit.
        let budget = depth + 2;
        let result = heap
            .observe_results(&[root as u64], &reps, &layout, budget)
            .unwrap();
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].node_count(), depth + 2);
        let HaskellValue::Con(identity, fields) = &result[0] else {
            panic!("expected constructor result")
        };
        assert_eq!(*identity, DataConId(10));
        let mut leaf = &result[0];
        for _ in 0..depth {
            let HaskellValue::Con(_, children) = leaf else {
                panic!("expected constructor chain")
            };
            leaf = &children[0];
        }
        let HaskellValue::Con(leaf_identity, leaf_fields) = leaf else {
            panic!("expected leaf constructor")
        };
        assert_eq!(*leaf_identity, DataConId(20));
        assert_eq!(leaf_fields.len(), 1);
        assert!(matches!(
            &leaf_fields[0],
            HaskellValue::Lit(Literal::LitInt(value)) if *value == 42
        ));
        assert_eq!(fields.len(), 1);
    }

    #[test]
    fn cyclic_constructors_exhaust_budget_and_bridge_function_and_pap_as_the_closure_sentinel() {
        let statics = statics();
        let (nursery, descriptors, constructors, _) = constructor_chain(1, true);
        let root = nursery.as_ptr() as usize | usize::from(descriptors[0].tag());
        let reps = [RuntimeRep::LiftedRef];
        let layout = StorageLayout::for_reps(&target(), &reps).unwrap();
        let heap = ObservationHeap::new(&nursery, &statics, descriptors, &constructors).unwrap();
        assert!(matches!(
            heap.observe_results(&[root as u64], &reps, &layout, 3),
            Err(ObservationFailure::BudgetExceeded { limit: 3 })
        ));

        // A bare `Function`/`Pap` object observes to the reserved closure
        // sentinel rather than erroring -- see the comment on `expand`'s
        // `ObjectKind::Function | ObjectKind::Pap` arm: the real callable
        // stays live in the JIT heap and is applied by reference, never
        // through this bridged `HaskellValue`.
        let function_layout = StorageLayout::for_reps(&target(), &[]).unwrap();
        let function =
            Arc::new(ObjectDescriptor::new(ObjectKind::Function, function_layout, None).unwrap());
        let mut function_nursery = vec![0_u64; 2];
        unsafe { function.initialize_header(function_nursery.as_mut_ptr().cast()) };
        let function_root = function_nursery.as_ptr() as usize | usize::from(function.tag());
        let function_constructors = BTreeMap::new();
        let function_heap = ObservationHeap::new(
            &function_nursery,
            &statics,
            vec![function],
            &function_constructors,
        )
        .unwrap();
        let observed = function_heap
            .observe_results(&[function_root as u64], &reps, &layout, 1)
            .unwrap();
        assert_eq!(observed.len(), 1);
        assert!(matches!(
            &observed[0],
            HaskellValue::Con(id, fields) if *id == crate::observation::CLOSURE_SENTINEL && fields.is_empty()
        ));

        let pap_layout = StorageLayout::for_reps(&target(), &[]).unwrap();
        let pap = Arc::new(ObjectDescriptor::new(ObjectKind::Pap, pap_layout, None).unwrap());
        let mut pap_nursery = vec![0_u64; 2];
        unsafe { pap.initialize_header(pap_nursery.as_mut_ptr().cast()) };
        let pap_root = pap_nursery.as_ptr() as usize | usize::from(pap.tag());
        let pap_heap =
            ObservationHeap::new(&pap_nursery, &statics, vec![pap], &function_constructors)
                .unwrap();
        let observed = pap_heap
            .observe_results(&[pap_root as u64], &reps, &layout, 1)
            .unwrap();
        assert_eq!(observed.len(), 1);
        assert!(matches!(
            &observed[0],
            HaskellValue::Con(id, fields) if *id == crate::observation::CLOSURE_SENTINEL && fields.is_empty()
        ));

        let address_reps = [RuntimeRep::Address];
        let address_layout = StorageLayout::for_reps(&target(), &address_reps).unwrap();
        assert!(matches!(
            function_heap.observe_results(&[0], &address_reps, &address_layout, 1),
            Err(ObservationFailure::Address {
                origin: AddressOrigin::Null
            })
        ));
    }

    #[test]
    fn constructor_child_errors_are_reported_in_source_order() {
        let statics = statics();
        let parent_layout =
            StorageLayout::for_reps(&target(), &[RuntimeRep::Address, RuntimeRep::LiftedRef])
                .unwrap();
        let parent = Arc::new(ObjectDescriptor::constructor(1, parent_layout, None).unwrap());
        let function_layout = StorageLayout::for_reps(&target(), &[]).unwrap();
        let function =
            Arc::new(ObjectDescriptor::new(ObjectKind::Function, function_layout, None).unwrap());
        let mut nursery = vec![0_u64; 5];
        unsafe {
            parent.initialize_header(nursery.as_mut_ptr().cast());
            function.initialize_header(nursery.as_mut_ptr().add(3).cast());
        }
        nursery[2] = ((nursery.as_ptr() as usize + 3 * 8) | usize::from(function.tag())) as u64;
        let constructors = BTreeMap::from([(
            parent.initial_header_word(),
            ConstructorObservation {
                identity: DataConId(30),
                fields: vec![RuntimeRep::Address, RuntimeRep::LiftedRef],
            },
        )]);
        let heap = ObservationHeap::new(&nursery, &statics, vec![parent, function], &constructors)
            .unwrap();
        let reps = [RuntimeRep::LiftedRef];
        let layout = StorageLayout::for_reps(&target(), &reps).unwrap();
        let root = nursery.as_ptr() as usize | 1;
        assert!(matches!(
            heap.observe_results(&[root as u64], &reps, &layout, 3),
            Err(ObservationFailure::Address {
                origin: AddressOrigin::Null
            })
        ));
    }
}
