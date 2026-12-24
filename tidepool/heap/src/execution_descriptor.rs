use crate::external_storage::{ExternalStorageKind, ExternalStorageValidationError};
use crate::managed_reference::{constructor_tag as canonical_constructor_tag, DESCRIPTOR_TAG};
use std::num::NonZeroU32;
use tidepool_repr::execution_schema::{LayoutError, Signature, StorageField, StorageLayout};

/// Prepared objects use a descriptor pointer plus low-bit state in one word.
/// The original descriptor survives forwarding, so allocation extent never
/// depends on the object's current contents.
pub const DESCRIPTOR_HEADER_SIZE: u32 = 8;
pub const FORWARDING_POINTER_OFFSET: usize = 8;
const HEADER_STATE_MASK: usize = 7;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(usize)]
pub enum DescriptorState {
    /// Word 8 retains the first payload component (or unused minimum padding).
    Live = 0,
    /// Word 8 is the collector's managed relocation target.
    Forwarded = 1,
    /// A thunk has an active update obligation. Captures, including word 8,
    /// retain their original layout until that obligation is settled.
    Evaluating = 2,
    /// A thunk's word 8 is its managed WHNF indirection target. Former capture
    /// slots are dead and must not be traced. The original extent is unchanged.
    Updated = 3,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ObjectKind {
    Function,
    Pap,
    Thunk,
    Constructor,
    Continuation,
    /// A fixed-size managed handle for a machine-ledger-owned payload. Its
    /// Address slot is an explicit external edge, not an inferred managed ref.
    External(ExternalStorageKind),
}

impl ObjectKind {
    pub(crate) fn is_evaluated(self) -> bool {
        matches!(
            self,
            Self::Constructor | Self::Function | Self::Pap | Self::External(_)
        )
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EntryMetadata {
    signature: Signature,
    code_identity: u64,
}

impl EntryMetadata {
    pub fn new(signature: Signature, code_identity: u64) -> Self {
        Self {
            signature,
            code_identity,
        }
    }

    pub fn signature(&self) -> &Signature {
        &self.signature
    }

    pub fn code_identity(&self) -> u64 {
        self.code_identity
    }
}

/// Immutable physical description shared by allocation, tracing and emission.
#[derive(Clone, Debug, Eq, PartialEq)]
#[repr(align(8))]
pub struct ObjectDescriptor {
    kind: ObjectKind,
    /// Evaluatedness evidence published with managed results.  Thunks and
    /// continuations intentionally carry no evaluated tag.
    tag: u8,
    /// Original one-based constructor number, retained for evidence checks.
    constructor_tag: Option<NonZeroU32>,
    payload: StorageLayout,
    entry: Option<EntryMetadata>,
    payload_base: u32,
    allocation_alignment: u32,
    allocation_extent: u32,
    trace_offsets: Vec<u32>,
}

/// One logical payload field of a descriptor-owned object. A `Void` field has
/// no storage; an absent lookup index is outside the logical payload entirely.
#[derive(Clone, Copy, Debug)]
pub enum DescriptorLogicalField<'a> {
    Void,
    Stored {
        storage: &'a StorageField,
        object_offset: u32,
    },
}

#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
pub enum DescriptorConstructionError {
    #[error(transparent)]
    Layout(#[from] LayoutError),
    #[error("constructor descriptor requires a nonzero authoritative tag")]
    MissingConstructorTag,
    #[error("constructor tag {0} is not a valid authoritative tag")]
    InvalidConstructorTag(u32),
    #[error("external descriptor requires the fixed external-handle constructor")]
    ExternalLayout,
}

#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
pub enum DescriptorTraceError {
    #[error("object header names descriptor {actual:#x}, expected {expected:#x}")]
    HeaderIdentity { expected: usize, actual: usize },
    #[error("invalid prepared object header state {state}")]
    HeaderState { state: usize },
    #[error("header state {state:?} is invalid for {kind:?}")]
    StateForKind {
        state: DescriptorState,
        kind: ObjectKind,
    },
    #[error("forwarded object cannot be used as a live tracing snapshot")]
    ForwardedObject,
    #[error("managed pointer {address:#x} is not an object start in the source space")]
    InvalidManagedPointer { address: usize },
    #[error("object header names unknown descriptor {address:#x}")]
    UnknownDescriptor { address: usize },
    #[error("object at {address:#x} is not aligned to {alignment} bytes")]
    Misaligned { address: usize, alignment: u32 },
    #[error("copy requires {required} bytes but destination contains {available}")]
    InsufficientSpace { required: usize, available: usize },
    #[error("descriptor metadata allocation failed")]
    MetadataAllocation,
    #[error("descriptor metadata does not match the prepared operation")]
    MetadataIntegrity,
    #[error("copy source/destination ranges are invalid or overlap")]
    InvalidRange,
    #[error("descriptor object extent {declared} exceeds readable bytes {available}")]
    Truncated { declared: u32, available: usize },
    #[error("descriptor trace slot at offset {offset} exceeds object extent {extent}")]
    InvalidOffset { offset: u32, extent: u32 },
    #[error("managed reference {address:#x} carries contradictory tag {tag}")]
    InvalidManagedTag { address: usize, tag: u8 },
    #[error("tagged null managed reference {value:#x}")]
    TaggedNull { value: usize },
    #[error("updated thunk chain contains a cycle at {address:#x}")]
    UpdatedCycle { address: usize },
    #[error("updated thunk does not terminate at an evaluated value")]
    InvalidUpdatedTarget,
    #[error("external handle has no authenticated payload owner")]
    MissingExternalOwner,
    #[error("invalid external payload: {0:?}")]
    ExternalPayload(ExternalStorageValidationError),
    #[error("object at {address:#x} is a continuation; a parked frame never leaves its machine")]
    ContinuationInParcel { address: usize },
    #[error("object at {address:#x} is under evaluation; only a quiescent graph crosses machines")]
    EvaluatingInParcel { address: usize },
}

impl ObjectDescriptor {
    pub fn new(
        kind: ObjectKind,
        payload: StorageLayout,
        entry: Option<EntryMetadata>,
    ) -> Result<Self, DescriptorConstructionError> {
        let tag = match kind {
            ObjectKind::Function | ObjectKind::Pap => DESCRIPTOR_TAG,
            ObjectKind::Thunk | ObjectKind::Continuation => 0,
            ObjectKind::Constructor => {
                return Err(DescriptorConstructionError::MissingConstructorTag)
            }
            ObjectKind::External(_) => return Err(DescriptorConstructionError::ExternalLayout),
        };
        Self::with_tag(kind, tag, None, payload, entry)
    }

    /// External handles have one raw payload identity at word 8. The payload
    /// owner, never the descriptor's managed-root mask, authenticates its slots.
    pub fn external(
        kind: ExternalStorageKind,
        target: &tidepool_repr::execution_schema::TargetDescriptor,
    ) -> Result<Self, DescriptorConstructionError> {
        let payload = StorageLayout::for_reps(
            target,
            &[tidepool_repr::execution_schema::RuntimeRep::Address],
        )?;
        Self::with_tag(
            ObjectKind::External(kind),
            DESCRIPTOR_TAG,
            None,
            payload,
            None,
        )
    }

    pub fn external_kind(&self) -> Option<ExternalStorageKind> {
        match self.kind {
            ObjectKind::External(kind) => Some(kind),
            _ => None,
        }
    }

    /// Construct an algebraic-constructor descriptor from its authoritative
    /// one-based family tag.  The descriptor owns the canonical managed tag;
    /// callers cannot accidentally publish an untagged constructor result.
    pub fn constructor(
        tag: u32,
        payload: StorageLayout,
        entry: Option<EntryMetadata>,
    ) -> Result<Self, DescriptorConstructionError> {
        let authoritative =
            NonZeroU32::new(tag).ok_or(DescriptorConstructionError::InvalidConstructorTag(tag))?;
        let tag = canonical_constructor_tag(tag)
            .ok_or(DescriptorConstructionError::InvalidConstructorTag(tag))?;
        Self::with_tag(
            ObjectKind::Constructor,
            tag,
            Some(authoritative),
            payload,
            entry,
        )
    }

    fn with_tag(
        kind: ObjectKind,
        tag: u8,
        constructor_tag: Option<NonZeroU32>,
        payload: StorageLayout,
        entry: Option<EntryMetadata>,
    ) -> Result<Self, DescriptorConstructionError> {
        let header_size = DESCRIPTOR_HEADER_SIZE;
        let allocation_alignment = payload.alignment().max(header_size.next_power_of_two());
        let payload_base = descriptor_align_up(header_size, payload.alignment())?;
        let unrounded = payload_base
            .checked_add(payload.payload_size())
            .ok_or(LayoutError::Overflow)?
            .max(16);
        let allocation_extent = descriptor_align_up(unrounded, allocation_alignment)?;
        let trace_offsets = payload
            .managed_root_offsets()
            .iter()
            .map(|offset| {
                payload_base
                    .checked_add(*offset)
                    .ok_or(LayoutError::Overflow)
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self {
            kind,
            tag,
            constructor_tag,
            payload,
            entry,
            payload_base,
            allocation_alignment,
            allocation_extent,
            trace_offsets,
        })
    }

    pub fn kind(&self) -> ObjectKind {
        self.kind
    }

    pub fn tag(&self) -> u8 {
        self.tag
    }

    pub fn constructor_tag(&self) -> Option<NonZeroU32> {
        self.constructor_tag
    }

    pub fn payload(&self) -> &StorageLayout {
        &self.payload
    }

    /// Resolve a logical field using the descriptor's canonical payload and
    /// object layout. `None` means an invalid index, distinct from `Void`.
    pub fn logical_field(&self, index: usize) -> Option<DescriptorLogicalField<'_>> {
        let stored = self.payload.logical_to_stored().get(index)?;
        Some(match stored {
            None => DescriptorLogicalField::Void,
            Some(stored) => {
                // StorageLayout only exposes fields produced by for_reps;
                // each field lies inside payload_size, whose sum with the
                // payload base was checked in with_tag.
                let storage = &self.payload.fields()[*stored as usize];
                let object_offset = self
                    .payload_base
                    .checked_add(storage.offset())
                    .expect("descriptor construction checked payload extent");
                DescriptorLogicalField::Stored {
                    storage,
                    object_offset,
                }
            }
        })
    }

    pub fn entry(&self) -> Option<&EntryMetadata> {
        self.entry.as_ref()
    }

    pub fn payload_base(&self) -> u32 {
        self.payload_base
    }

    pub fn allocation_alignment(&self) -> u32 {
        self.allocation_alignment
    }

    pub fn allocation_extent(&self) -> u32 {
        self.allocation_extent
    }

    pub fn trace_offsets(&self) -> &[u32] {
        &self.trace_offsets
    }

    /// Return the published payload identity carried by an external handle.
    /// The identity is authenticated by the caller's [`ExternalPayloadOwner`];
    /// this method only validates the descriptor-owned handle slot.
    ///
    /// # Safety
    /// `ptr` names writable storage for an initialized object described by
    /// `self`, readable for `available` bytes.
    pub unsafe fn external_payload_slot(
        &self,
        ptr: *mut u8,
        available: usize,
    ) -> Result<*mut *mut u8, DescriptorTraceError> {
        if self.external_kind().is_none() {
            return Err(DescriptorTraceError::MissingExternalOwner);
        }
        self.state(ptr, available)?;
        let offset = self.payload_base as usize;
        let end = offset.checked_add(std::mem::size_of::<*mut u8>()).ok_or(
            DescriptorTraceError::InvalidOffset {
                offset: self.payload_base,
                extent: self.allocation_extent,
            },
        )?;
        if end > self.allocation_extent as usize {
            return Err(DescriptorTraceError::InvalidOffset {
                offset: self.payload_base,
                extent: self.allocation_extent,
            });
        }
        Ok(ptr.add(offset).cast())
    }

    /// Word emitted by both the native allocator and host marshalling.
    /// Its address is valid only while this descriptor remains pinned and owned.
    pub fn initial_header_word(&self) -> usize {
        self as *const Self as usize
    }

    /// Initialize the prepared collector-owned header from this descriptor.
    /// Payload initialization remains the caller's responsibility and must not
    /// begin unless allocation succeeded.
    ///
    /// # Safety
    ///
    /// `ptr` must name writable storage of at least `allocation_extent` bytes.
    /// This descriptor must remain at a stable address, owned for the entire
    /// lifetime of the object and every relocated copy (normally via `Arc`).
    pub unsafe fn initialize_header(&self, ptr: *mut u8) {
        std::ptr::write_unaligned(ptr.cast::<usize>(), self.initial_header_word());
    }

    /// Inspect a header against known, owned descriptor metadata. Never
    /// dereference the untrusted descriptor address read from object bytes.
    ///
    /// # Safety
    /// `ptr` is readable for `available` bytes.
    pub unsafe fn state(
        &self,
        ptr: *const u8,
        available: usize,
    ) -> Result<DescriptorState, DescriptorTraceError> {
        if available < self.allocation_extent as usize {
            return Err(DescriptorTraceError::Truncated {
                declared: self.allocation_extent,
                available,
            });
        }
        let word = std::ptr::read_unaligned(ptr.cast::<usize>());
        let actual = word & !HEADER_STATE_MASK;
        let expected = self.initial_header_word();
        if actual != expected {
            return Err(DescriptorTraceError::HeaderIdentity { expected, actual });
        }
        let state = match word & HEADER_STATE_MASK {
            0 => Ok(DescriptorState::Live),
            1 => Ok(DescriptorState::Forwarded),
            2 => Ok(DescriptorState::Evaluating),
            3 => Ok(DescriptorState::Updated),
            state => Err(DescriptorTraceError::HeaderState { state }),
        }?;
        if matches!(
            state,
            DescriptorState::Evaluating | DescriptorState::Updated
        ) && self.kind != ObjectKind::Thunk
        {
            return Err(DescriptorTraceError::StateForKind {
                state,
                kind: self.kind,
            });
        }
        Ok(state)
    }

    /// Install forwarding during the non-fallible commit phase of collection.
    /// Original allocation extent remains in the retained descriptor.
    ///
    /// # Safety
    /// Source is a validated live allocation described by `self`, at least two
    /// words long; destination is its fully initialized relocated copy. No
    /// concurrent observer or collector may inspect this transition.
    pub unsafe fn install_forwarding(&self, source: *mut u8, destination: *mut u8) {
        std::ptr::write_unaligned(
            source.add(FORWARDING_POINTER_OFFSET).cast::<*mut u8>(),
            destination,
        );
        std::ptr::write_unaligned(
            source.cast::<usize>(),
            self.initial_header_word() | DescriptorState::Forwarded as usize,
        );
    }

    /// Install a forwarding pointer that also carries the managed evidence
    /// produced by resolving an updated thunk.  The forwarding header itself
    /// remains untagged state metadata; only its relocation target is encoded.
    ///
    /// # Safety
    /// Same requirements as [`Self::install_forwarding`].
    pub unsafe fn install_forwarding_tagged(&self, source: *mut u8, destination: usize) {
        std::ptr::write_unaligned(
            source.add(FORWARDING_POINTER_OFFSET).cast::<usize>(),
            destination,
        );
        std::ptr::write_unaligned(
            source.cast::<usize>(),
            self.initial_header_word() | DescriptorState::Forwarded as usize,
        );
    }

    /// Visit the current state's managed slots. Live/evaluating payloads use
    /// `StorageLayout`; updated thunks trace only their word-8 target.
    /// Address and numeric fields are never reclassified by inspecting their
    /// bits. The caller supplies this descriptor from the compiled entry's
    /// stable metadata; legacy tag/count scanning is not consulted.
    ///
    /// # Safety
    ///
    /// `ptr` must name an initialized object described by `self`, readable and
    /// writable for `available` bytes. Every visited reference slot must be
    /// initialized before this call.
    pub unsafe fn for_each_trace_slot(
        &self,
        ptr: *mut u8,
        available: usize,
        mut visit: impl FnMut(*mut *mut u8),
    ) -> Result<(), DescriptorTraceError> {
        // Managed-only walkers intentionally reject external handles. The
        // owner-aware collector expands the payload through its authenticated
        // ExternalPayloadOwner view before visiting managed slots.
        if self.external_kind().is_some() {
            return Err(DescriptorTraceError::MissingExternalOwner);
        }
        match self.state(ptr, available)? {
            DescriptorState::Forwarded => return Err(DescriptorTraceError::ForwardedObject),
            DescriptorState::Updated => {
                visit(ptr.add(FORWARDING_POINTER_OFFSET).cast());
                return Ok(());
            }
            DescriptorState::Live | DescriptorState::Evaluating => {}
        }
        for &offset in &self.trace_offsets {
            let slot_size = u32::try_from(std::mem::size_of::<*mut u8>()).map_err(|_| {
                DescriptorTraceError::InvalidOffset {
                    offset,
                    extent: self.allocation_extent,
                }
            })?;
            let end = offset
                .checked_add(slot_size)
                .ok_or(DescriptorTraceError::InvalidOffset {
                    offset,
                    extent: self.allocation_extent,
                })?;
            if end > self.allocation_extent {
                return Err(DescriptorTraceError::InvalidOffset {
                    offset,
                    extent: self.allocation_extent,
                });
            }
            visit(ptr.add(offset as usize) as *mut *mut u8);
        }
        Ok(())
    }
}

fn descriptor_align_up(value: u32, alignment: u32) -> Result<u32, LayoutError> {
    let mask = alignment.checked_sub(1).ok_or(LayoutError::Overflow)?;
    if !alignment.is_power_of_two() {
        return Err(LayoutError::Overflow);
    }
    value
        .checked_add(mask)
        .map(|sum| sum & !mask)
        .ok_or(LayoutError::Overflow)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gc::raw::{cheney_copy_descriptors, DescriptorSpace};
    use crate::layout;
    use std::sync::Arc;
    use tidepool_repr::execution_schema::{Architecture, Endianness, RuntimeRep, TargetDescriptor};

    fn target() -> TargetDescriptor {
        TargetDescriptor {
            architecture: Architecture::X86_64,
            endianness: Endianness::Little,
            pointer_width: 64,
            word_width: 64,
            abi: "system-v".into(),
            features: Vec::new(),
        }
    }

    #[test]
    fn descriptors_own_canonical_evaluatedness_tags() {
        let empty = StorageLayout::for_reps(&target(), &[]).unwrap();
        assert_eq!(
            ObjectDescriptor::new(ObjectKind::Function, empty.clone(), None)
                .unwrap()
                .tag(),
            7
        );
        assert_eq!(
            ObjectDescriptor::new(ObjectKind::Pap, empty.clone(), None)
                .unwrap()
                .tag(),
            7
        );
        assert_eq!(
            ObjectDescriptor::new(ObjectKind::Thunk, empty.clone(), None)
                .unwrap()
                .tag(),
            0
        );
        assert_eq!(
            ObjectDescriptor::new(ObjectKind::Continuation, empty.clone(), None)
                .unwrap()
                .tag(),
            0
        );
        assert_eq!(
            ObjectDescriptor::constructor(1, empty.clone(), None)
                .unwrap()
                .tag(),
            1
        );
        let wide = ObjectDescriptor::constructor(700, empty.clone(), None).unwrap();
        assert_eq!(wide.tag(), 7);
        assert_eq!(wide.constructor_tag().map(NonZeroU32::get), Some(700));
        assert_eq!(
            ObjectDescriptor::constructor(7, empty.clone(), None)
                .unwrap()
                .tag(),
            7
        );
        assert!(matches!(
            ObjectDescriptor::constructor(0, empty, None),
            Err(DescriptorConstructionError::InvalidConstructorTag(0))
        ));
    }

    #[test]
    fn thunk_state_changes_trace_shape_without_changing_extent() {
        let descriptor = ObjectDescriptor::new(
            ObjectKind::Thunk,
            StorageLayout::for_reps(&target(), &[RuntimeRep::Address, RuntimeRep::LiftedRef])
                .unwrap(),
            None,
        )
        .unwrap();
        let extent = descriptor.allocation_extent() as usize;
        let mut words = vec![0_u64; extent / 8];
        let object = words.as_mut_ptr().cast::<u8>();
        let mut offsets = Vec::new();
        unsafe {
            descriptor.initialize_header(object);
            std::ptr::write(
                object.cast::<usize>(),
                descriptor.initial_header_word() | DescriptorState::Evaluating as usize,
            );
            descriptor
                .for_each_trace_slot(object, extent, |slot| {
                    offsets.push(slot as usize - object as usize)
                })
                .unwrap();
            assert_eq!(offsets, vec![16]);
            offsets.clear();
            std::ptr::write(
                object.cast::<usize>(),
                descriptor.initial_header_word() | DescriptorState::Updated as usize,
            );
            descriptor
                .for_each_trace_slot(object, extent, |slot| {
                    offsets.push(slot as usize - object as usize)
                })
                .unwrap();
            assert_eq!(offsets, vec![8]);
            assert_eq!(descriptor.allocation_extent() as usize, extent);
        }
    }

    #[test]
    fn only_thunks_may_have_update_states() {
        let descriptor = ObjectDescriptor::constructor(
            1,
            StorageLayout::for_reps(&target(), &[]).unwrap(),
            None,
        )
        .unwrap();
        let mut words = [0_u64; 2];
        for state in [DescriptorState::Evaluating, DescriptorState::Updated] {
            words[0] = (descriptor.initial_header_word() | state as usize) as u64;
            assert!(matches!(
                unsafe { descriptor.state(words.as_ptr().cast(), 16) },
                Err(DescriptorTraceError::StateForKind { .. })
            ));
        }
    }

    #[test]
    fn descriptor_trace_moves_only_managed_reference_slots() {
        let reps = [
            RuntimeRep::Void,
            RuntimeRep::Word(8),
            RuntimeRep::LiftedRef,
            RuntimeRep::Float(64),
            RuntimeRep::UnliftedRef,
            RuntimeRep::Address,
        ];
        let descriptor = ObjectDescriptor::constructor(
            1,
            StorageLayout::for_reps(&target(), &reps).unwrap(),
            None,
        )
        .unwrap();
        let mut owner = vec![0u64; (descriptor.allocation_extent() as usize).div_ceil(8)];
        let mut from = vec![0u64; (layout::LIT_SIZE * 2).div_ceil(8)];
        let mut to = vec![0u8; layout::LIT_SIZE * 2];
        let owner_ptr = owner.as_mut_ptr() as *mut u8;
        let owner_len = std::mem::size_of_val(owner.as_slice());
        let from_ptr = from.as_mut_ptr() as *mut u8;
        let from_len = std::mem::size_of_val(from.as_slice());
        unsafe {
            descriptor.initialize_header(owner_ptr);
            layout::write_header(from_ptr, layout::TAG_LIT, layout::LIT_SIZE as u32);
            layout::write_header(
                from_ptr.add(layout::LIT_SIZE),
                layout::TAG_LIT,
                layout::LIT_SIZE as u32,
            );
            let first = owner_ptr.add(descriptor.trace_offsets()[0] as usize) as *mut *mut u8;
            let second = owner_ptr.add(descriptor.trace_offsets()[1] as usize) as *mut *mut u8;
            *first = from_ptr;
            *second = from_ptr.add(layout::LIT_SIZE);
            let address_field = owner_ptr.add(40) as *mut u64;
            let pointer_looking_bits = from_ptr as u64;
            *address_field = pointer_looking_bits;

            let mut roots = Vec::new();
            descriptor
                .for_each_trace_slot(owner_ptr, owner_len, |slot| roots.push(slot))
                .unwrap();
            assert_eq!(roots, vec![first, second]);
            let result =
                crate::gc::raw::cheney_copy(&roots, from_ptr, from_ptr.add(from_len), &mut to);
            assert_eq!(result.bytes_copied, layout::LIT_SIZE * 2);
            assert_eq!(*first, to.as_mut_ptr());
            assert_eq!(*second, to.as_mut_ptr().add(layout::LIT_SIZE));
            assert_eq!(*address_field, pointer_looking_bits);
        }
    }

    #[test]
    fn descriptor_trace_refuses_truncated_object_before_visiting_slots() {
        let descriptor = ObjectDescriptor::constructor(
            1,
            StorageLayout::for_reps(&target(), &[RuntimeRep::LiftedRef]).unwrap(),
            None,
        )
        .unwrap();
        let mut object = vec![0u8; descriptor.allocation_extent() as usize];
        let mut visited = false;
        let error = unsafe {
            descriptor
                .for_each_trace_slot(object.as_mut_ptr(), object.len() - 1, |_| visited = true)
        }
        .unwrap_err();
        assert!(!visited);
        assert!(matches!(error, DescriptorTraceError::Truncated { .. }));
    }

    #[repr(align(16))]
    struct Arena([u8; 256]);

    #[test]
    fn compact_header_checks_identity_and_retains_extent_after_forwarding() {
        let descriptor = ObjectDescriptor::new(
            ObjectKind::Thunk,
            StorageLayout::for_reps(&target(), &[RuntimeRep::LiftedRef; 8]).unwrap(),
            None,
        )
        .unwrap();
        let other = ObjectDescriptor::new(
            ObjectKind::Thunk,
            StorageLayout::for_reps(&target(), &[]).unwrap(),
            None,
        )
        .unwrap();
        let mut source = Arena([0; 256]);
        let mut destination = Arena([0; 256]);
        let pointer = source.0.as_mut_ptr();
        let extent = descriptor.allocation_extent();
        unsafe {
            descriptor.initialize_header(pointer);
            assert_eq!(
                descriptor.state(pointer, source.0.len()).unwrap(),
                DescriptorState::Live
            );
            assert!(matches!(
                other.state(pointer, source.0.len()),
                Err(DescriptorTraceError::HeaderIdentity { .. })
            ));
            std::ptr::copy_nonoverlapping(pointer, destination.0.as_mut_ptr(), extent as usize);
            descriptor.install_forwarding(pointer, destination.0.as_mut_ptr());
            assert_eq!(
                descriptor.state(pointer, source.0.len()).unwrap(),
                DescriptorState::Forwarded
            );
            assert_eq!(
                descriptor
                    .state(destination.0.as_ptr(), destination.0.len())
                    .unwrap(),
                DescriptorState::Live
            );
            assert_eq!(descriptor.allocation_extent(), extent);
            assert_eq!(
                std::ptr::read_unaligned(pointer.add(FORWARDING_POINTER_OFFSET).cast::<*mut u8>()),
                destination.0.as_mut_ptr()
            );
            assert!(matches!(
                descriptor.for_each_trace_slot(pointer, source.0.len(), |_| panic!(
                    "forwarded payload visited"
                )),
                Err(DescriptorTraceError::ForwardedObject)
            ));
        }
    }

    #[test]
    fn descriptor_copy_rejects_partial_initialized_region_before_copying() {
        let descriptor = Arc::new(
            ObjectDescriptor::constructor(
                1,
                StorageLayout::for_reps(&target(), &[]).unwrap(),
                None,
            )
            .unwrap(),
        );
        let mut source = Arena([0; 256]);
        let mut destination = Arena([0; 256]);
        let pointer = source.0.as_mut_ptr();
        let layouts = [Arc::clone(&descriptor)];
        let mut space = DescriptorSpace::new(layouts.iter().cloned()).unwrap();
        unsafe {
            descriptor.initialize_header(pointer);
        }
        let before = source.0;
        let error = unsafe {
            cheney_copy_descriptors(
                &[],
                pointer,
                descriptor.allocation_extent() as usize - 8,
                &mut destination.0,
                &mut space,
            )
        }
        .err()
        .expect("partially included allocation must fail");
        assert!(matches!(error, DescriptorTraceError::Truncated { .. }));
        assert_eq!(source.0, before);
    }

    #[test]
    fn descriptor_copy_capacity_failure_preserves_source_roots_and_destination() {
        let descriptor = Arc::new(
            ObjectDescriptor::constructor(
                1,
                StorageLayout::for_reps(&target(), &[RuntimeRep::Int(64), RuntimeRep::Int(64)])
                    .unwrap(),
                None,
            )
            .unwrap(),
        );
        let mut source = Arena([0; 256]);
        let mut destination = Arena([0x5a; 256]);
        let pointer = source.0.as_mut_ptr();
        let extent = descriptor.allocation_extent() as usize;
        let layouts = [Arc::clone(&descriptor)];
        let mut space = DescriptorSpace::new(layouts.iter().cloned()).unwrap();
        unsafe {
            descriptor.initialize_header(pointer);
        }
        let before = source.0;
        let mut root = pointer;
        let error = unsafe {
            cheney_copy_descriptors(
                &[&mut root],
                pointer,
                extent,
                &mut destination.0[..extent - 1],
                &mut space,
            )
        }
        .err()
        .expect("insufficient destination must fail");
        assert!(matches!(
            error,
            DescriptorTraceError::InsufficientSpace { .. }
        ));
        assert_eq!(root, pointer);
        assert_eq!(source.0, before);
        assert_eq!(destination.0, [0x5a; 256]);
    }

    #[test]
    fn descriptor_copy_rejects_late_interior_child_after_terminal_partial_mutation() {
        let owner = Arc::new(
            ObjectDescriptor::constructor(
                1,
                StorageLayout::for_reps(&target(), &[RuntimeRep::LiftedRef, RuntimeRep::LiftedRef])
                    .unwrap(),
                None,
            )
            .unwrap(),
        );
        let child = Arc::new(
            ObjectDescriptor::constructor(
                1,
                StorageLayout::for_reps(&target(), &[]).unwrap(),
                None,
            )
            .unwrap(),
        );
        let mut source = Arena([0; 256]);
        let mut destination = Arena([0x5a; 256]);
        let pointer = source.0.as_mut_ptr();
        let owner_extent = owner.allocation_extent() as usize;
        let child_extent = child.allocation_extent() as usize;
        let child_pointer = unsafe { pointer.add(owner_extent) };
        let layouts = [Arc::clone(&owner), Arc::clone(&child)];
        let mut space = DescriptorSpace::new(layouts.iter().cloned()).unwrap();
        unsafe {
            owner.initialize_header(pointer);
            child.initialize_header(child_pointer);
            std::ptr::write(
                pointer
                    .add(owner.trace_offsets()[0] as usize)
                    .cast::<*mut u8>(),
                child_pointer,
            );
            std::ptr::write(
                pointer
                    .add(owner.trace_offsets()[1] as usize)
                    .cast::<*mut u8>(),
                child_pointer.add(8),
            );
        }
        let mut root = pointer;
        let error = unsafe {
            cheney_copy_descriptors(
                &[&mut root],
                pointer,
                owner_extent + child_extent,
                &mut destination.0,
                &mut space,
            )
        }
        .err()
        .expect("interior reference must fail");
        assert!(matches!(
            error,
            DescriptorTraceError::InvalidManagedPointer { .. }
        ));
        assert_ne!(
            root, pointer,
            "terminal failure may relocate roots before rejecting an edge"
        );
        unsafe {
            assert_eq!(
                owner.state(pointer, owner_extent).unwrap(),
                DescriptorState::Forwarded
            );
            assert_eq!(
                child.state(child_pointer, child_extent).unwrap(),
                DescriptorState::Forwarded
            );
        }
        assert_ne!(destination.0, [0x5a; 256]);
    }

    #[test]
    fn descriptor_copy_packs_mixed_layouts_on_eight_byte_boundaries() {
        let narrow = Arc::new(
            ObjectDescriptor::constructor(
                1,
                StorageLayout::for_reps(&target(), &[RuntimeRep::Word(64), RuntimeRep::Word(64)])
                    .unwrap(),
                None,
            )
            .unwrap(),
        );
        let wide = Arc::new(
            ObjectDescriptor::constructor(
                1,
                StorageLayout::for_reps(&target(), &[RuntimeRep::Int(64)]).unwrap(),
                None,
            )
            .unwrap(),
        );
        let narrow_extent = narrow.allocation_extent() as usize;
        let wide_extent = wide.allocation_extent() as usize;
        let narrow_payload = [0x1234_5678_9abc_def0u64, 0xfedc_ba98_7654_3210];
        let wide_payload = -17i64;
        for wide_first in [false, true] {
            let mut source = Arena([0; 256]);
            let mut destination = Arena([0x5a; 256]);
            let pointer = source.0.as_mut_ptr();
            let wide_pointer = unsafe { pointer.add(narrow_extent) };
            let layouts = [Arc::clone(&narrow), Arc::clone(&wide)];
            let mut space = DescriptorSpace::new(layouts.iter().cloned()).unwrap();
            unsafe {
                narrow.initialize_header(pointer);
                wide.initialize_header(wide_pointer);
                for (index, value) in narrow_payload.iter().enumerate() {
                    pointer
                        .add(narrow.payload_base() as usize + index * 8)
                        .cast::<u64>()
                        .write(*value);
                }
                wide_pointer
                    .add(wide.payload_base() as usize)
                    .cast::<i64>()
                    .write(wide_payload);
            }
            // Array slots have deterministic relative addresses. Exercise both
            // orders without assuming which object the collector copies first.
            let mut roots = if wide_first {
                [wide_pointer, pointer]
            } else {
                [pointer, wide_pointer]
            };
            let slots: Vec<_> = roots
                .iter_mut()
                .rev()
                .map(|root| root as *mut *mut u8)
                .collect();
            let copied = unsafe {
                cheney_copy_descriptors(
                    &slots,
                    pointer,
                    narrow_extent + wide_extent,
                    &mut destination.0,
                    &mut space,
                )
                .unwrap()
            };
            let first = roots[usize::from(wide_first)];
            let second = roots[usize::from(!wide_first)];
            assert_eq!(first as usize % 8, 0);
            assert_eq!(second as usize % 8, 0);
            assert_eq!(copied.bytes_copied, narrow_extent + wide_extent);
            let destination_start = destination.0.as_ptr() as usize;
            let mut regions = [
                (first as usize, narrow_extent),
                (second as usize, wide_extent),
            ];
            regions.sort_unstable();
            assert_eq!(regions[0].0, destination_start);
            assert_eq!(regions[1].0, regions[0].0 + regions[0].1);
            assert_eq!(
                regions[1].0 + regions[1].1,
                destination_start + copied.bytes_copied
            );
            // The exact packed ranges above admit these reads independently of
            // the collector's traversal order and returned object headers.
            unsafe {
                assert_eq!(first.cast::<usize>().read(), narrow.initial_header_word());
                assert_eq!(second.cast::<usize>().read(), wide.initial_header_word());
                for (index, value) in narrow_payload.iter().enumerate() {
                    assert_eq!(
                        first
                            .add(narrow.payload_base() as usize + index * 8)
                            .cast::<u64>()
                            .read(),
                        *value
                    );
                }
                assert_eq!(
                    second
                        .add(wide.payload_base() as usize)
                        .cast::<i64>()
                        .read(),
                    wide_payload
                );
            }
            assert!(destination.0[copied.bytes_copied..]
                .iter()
                .all(|byte| *byte == 0x5a));
        }
    }

    #[test]
    fn logical_fields_distinguish_void_from_invalid_and_keep_object_offsets() {
        let descriptor = ObjectDescriptor::new(
            ObjectKind::Pap,
            StorageLayout::for_reps(
                &target(),
                &[
                    RuntimeRep::Void,
                    RuntimeRep::Word(8),
                    RuntimeRep::LiftedRef,
                    RuntimeRep::Float(64),
                    RuntimeRep::Void,
                    RuntimeRep::Address,
                ],
            )
            .unwrap(),
            None,
        )
        .unwrap();
        assert!(matches!(
            descriptor.logical_field(0),
            Some(DescriptorLogicalField::Void)
        ));
        assert!(matches!(
            descriptor.logical_field(4),
            Some(DescriptorLogicalField::Void)
        ));
        assert!(descriptor.logical_field(6).is_none());
        for (logical, rep, size, alignment, offset) in [
            (1, RuntimeRep::Word(8), 1, 1, 8),
            (2, RuntimeRep::LiftedRef, 8, 8, 16),
            (3, RuntimeRep::Float(64), 8, 8, 24),
            (5, RuntimeRep::Address, 8, 8, 32),
        ] {
            let Some(DescriptorLogicalField::Stored {
                storage,
                object_offset,
            }) = descriptor.logical_field(logical)
            else {
                panic!("logical field {logical} must have storage");
            };
            assert_eq!(storage.logical_index(), logical as u32);
            assert_eq!(storage.rep(), rep);
            assert_eq!(storage.size(), size);
            assert_eq!(storage.alignment(), alignment);
            assert_eq!(object_offset, offset);
        }
        assert_eq!(descriptor.trace_offsets(), &[16]);
        assert_eq!(descriptor.allocation_extent(), 40);
    }
}
