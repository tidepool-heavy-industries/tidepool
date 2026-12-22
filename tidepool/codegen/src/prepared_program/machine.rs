//! Persistent ownership for every prepared compiled program installed on one
//! shared heap, each program addressing it through its own root block.
//!
//! `PreparedMachine` owns exactly one `MachineState`, one `VMContext`, one
//! nursery (inside that `MachineState`'s `GcState`), and one `OldSpace`.
//! Every installed program shares all of it. An `InstalledProgram` keeps its
//! code custody (`CompiledProgram`/`ProgramCustody`) and this machine's own
//! root block for the image (a fixed-address `RootWords`, see `roots.rs`),
//! published in the machine's root-block table at the image's slot so the
//! same compiled image runs on any machine that installed it; its contribution
//! to the shared heap (pinned descriptor layouts, instantiated static image)
//! is folded into the machine-wide `descriptors`/`descriptor_registry`/
//! `statics` sets and the shared `MachineState`'s descriptor space at install
//! time, not kept per-program.
//!
//! This is Path A from the design pass (see `plans/` "S2 restated"): a
//! mediated copy-at-import-time alternative was rejected because a closure
//! applied across programs runs the PRODUCER's code with the CONSUMER's
//! frame live, so the consumer's collector needs the producer's descriptors,
//! statics and stack maps regardless -- the unions this module builds are
//! required either way, and only sharing one heap gives identity (rung 2:
//! "reads the same persistent heap", not a re-imported copy).
//!
//! Every heap-managed value is addressed through the one shared
//! nursery/`OldSpace`, so a value handle produced by one program's code is,
//! structurally, just as usable as an argument to another program's entry as
//! a handle produced by that program itself: there is no "owner" to check. A
//! handle from a genuinely different `PreparedMachine` is rejected because
//! `ValueHandle`s are process-unique (`suspension::ValueHandle::fresh`) and
//! this machine's own `RootHandleLedger` simply never saw it minted --
//! ledger emptiness is what rejects a foreign handle.
//!
//! Installation extends one descriptor space and stack-map chain, reserves
//! space for all candidate heap tops, initializes them at the current nursery
//! cursor, then registers their persistent roots. A capacity collection can
//! move older programs' objects. Rollback preserves those moves and discards
//! only the candidate objects and registrations.

use super::instance::InstanceImage;
use super::roots::{InstallationEnvironment, OldSpaceScope, RootWords};
use super::run::{
    heap_top_extent, initialize_heap_tops, register_result_roots, runtime_error,
    runtime_error_for_status, runtime_error_from_machine,
    runtime_error_from_machine_or_observation, runtime_error_without_machine, try_root_words,
    try_words,
};
use super::{
    CompiledProgram, DescriptorMetadata, ExecutionError, ImportShapeFact, RunResult, Unsupported,
};
use crate::context::VMContext;
use crate::descriptor_bridge::{DescriptorMarshalError, DescriptorValue};
use crate::host_fns::{prepared_gc_trigger, RuntimeError};
use crate::machine::CancelHandle;
use crate::machine_state::{MachineDisposition, MachineFailure, MachineState};
use crate::native_stack::{NativeEntryAdmission, NativeStackScope};
use crate::old_space::OldSpace;
use crate::prepared_control::CallStatus;
use crate::resource_ledger::{
    ContinuationFrame, PreparedFrameEvidence, ResourceLedger, SiteDependencies, SiteDependency,
};
use crate::suspension::{ContinuationId, RealmId, ValueHandle};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::rc::Rc;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use tidepool_bridge::HaskellValue;
use tidepool_effect::{EffectRunPolicy, LivePayloadPolicy};
use tidepool_heap::execution_descriptor::ObjectDescriptor;
use tidepool_heap::static_region::StaticRegion;
use tidepool_repr::execution_schema::{ResultContract, RuntimeRep, SymbolIdentity, ValueId};
use tidepool_repr::{DataConId, PrincipalId};

mod batch;
mod native_slots;
pub use native_slots::{PreparedWorldNativeSlots, WorldNativeInstanceWitness};
#[cfg(test)]
mod literal_manifest_tests;
pub use batch::{
    BatchDependencyComponent, BatchDependencyGraph, BatchImport, BatchInstallReceipt,
    BatchLeaseRequest, BatchProgram, NativeExportRequest,
};

/// A compiled program and its custody. Deliberately !Send: code custody, its
/// VM context, and every live heap root stay on the thread that enters
/// generated code. A later resident owner may stow the whole machine under
/// its existing single-owner protocol; it must not split these fields into
/// independent registries.
///
/// `Shared` retains immutable native code supplied by an `Arc`, potentially
/// from another thread. Each installation owns a separate instance and
/// machine-local roots even when its code is shared.
enum ProgramCustody<'code> {
    Borrowed(&'code CompiledProgram),
    Shared(Arc<CompiledProgram>),
}

impl ProgramCustody<'_> {
    fn get(&self) -> &CompiledProgram {
        match self {
            Self::Borrowed(program) => program,
            Self::Shared(program) => program,
        }
    }

    /// The shareable image, when this custody is one: a borrowed program
    /// (test harnesses) has no owner a parcel could carry.
    fn shared(&self) -> Option<Arc<CompiledProgram>> {
        match self {
            Self::Borrowed(_) => None,
            Self::Shared(program) => Some(Arc::clone(program)),
        }
    }
}

/// Identifies one program installed on a [`PreparedMachine`]. Returned by
/// [`PreparedMachine::new`] and [`PreparedMachine::install_program`]; opaque
/// outside this module so only a machine that actually installed a program
/// can mint the id that later selects it. Ids are issued monotonically per
/// machine and never reused, so a retired program's id stays a typed
/// `UnknownProgram` rather than aliasing a later install.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct ProgramId(u32);

/// One mutable installation of a certified original group. The same image
/// can have several instances in one machine, each with separate CAFs.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct GroupInstanceId(ProgramId);

impl From<ProgramId> for GroupInstanceId {
    fn from(program: ProgramId) -> Self {
        Self(program)
    }
}

impl GroupInstanceId {
    #[cfg(test)]
    pub(crate) fn for_test(raw: u32) -> Self {
        Self(ProgramId(raw))
    }

    #[must_use]
    pub fn program(self) -> ProgramId {
        self.0
    }

    /// A read-only machine-local number for lost-owner evidence. It is not a
    /// persistent instance identity: another machine may issue the same
    /// number, and callers cannot reconstruct a live instance from it.
    #[must_use]
    pub fn raw(self) -> u32 {
        self.program().0
    }
}

/// Detachment expires every native witness even when remembered edges
/// still require the installation's descriptors and dispatch metadata.
enum RootAttachment {
    Attached,
    Native(Arc<native_slots::WorldNativeGroupMarker>),
    Detached,
}

#[derive(Default)]
struct Installations<'code> {
    /// Only installation and collection can use records with detached roots.
    retained: BTreeMap<ProgramId, InstalledProgram<'code>>,
}

impl<'code> Installations<'code> {
    fn attached(&self, id: ProgramId) -> Result<&InstalledProgram<'code>, ExecutionError> {
        let program = self
            .retained
            .get(&id)
            .ok_or(ExecutionError::UnknownProgram(id))?;
        program.require_attachment(id)?;
        Ok(program)
    }

    fn attached_mut(
        &mut self,
        id: ProgramId,
    ) -> Result<&mut InstalledProgram<'code>, ExecutionError> {
        let program = self
            .retained
            .get_mut(&id)
            .ok_or(ExecutionError::UnknownProgram(id))?;
        program.require_attachment(id)?;
        Ok(program)
    }
}

/// One installation's code custody, instance identity, machine-local roots,
/// and the descriptor/dispatch rows retirement must remove.
struct InstalledProgram<'code> {
    attachment: RootAttachment,
    program: ProgramCustody<'code>,
    instance: Arc<InstanceImage>,
    /// Collector-updated words for this machine's tops and imports.
    roots: RootWords,
    environment: Box<InstallationEnvironment>,
    statics: Arc<StaticRegion>,
    owned_headers: Vec<usize>,
    /// Authenticated dependencies of the exact installed import slots. Entry
    /// results conservatively retain these and their admitted argument tokens.
    sites: BTreeMap<usize, SiteDependencies>,
}

/// Proof that the machine is at a quiescent point: no generated frame is
/// live, no temporary root is registered, no observation borrows old space,
/// the heap exists and the machine is reusable. Minted only by
/// [`PreparedMachine::quiesce`] and consumed by the operations that may
/// move or free what running code could otherwise be using. The allocation
/// trigger has no `&mut PreparedMachine` and can never mint one.
#[must_use]
pub struct Quiescent(());

/// What one major collection retired, for the runtime to drain
/// synchronously: it removes the retired programs' facts and leases, and
/// it reads the counts as residency evidence.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RetirementReceipt {
    /// Programs retired, in id order.
    pub programs: Vec<ProgramId>,
    /// Root-block words freed with them.
    pub block_words: usize,
    /// Programs with detached roots whose metadata the surviving nursery
    /// or a remembered slot still needs. They stay installed, rootless, and
    /// are retried on the next major collection.
    pub deferred: Vec<ProgramId>,
    /// Prepared old-space bytes in use after the collection: the live
    /// descriptor objects, compacted into one arena. Retiring programs'
    /// blocks are detached before compaction, so their old objects leave in
    /// the same collection.
    pub old_bytes: usize,
    /// Prepared old-space bytes this collection's compaction reclaimed.
    pub compacted_bytes: usize,
}

/// Surviving nursery and remembered edges may still need metadata for an
/// otherwise unreachable program. The machine roots are already closed.
enum ProgramRoots {
    Machine,
    Survivors { live: BTreeSet<ProgramId> },
}

/// Machine residency counters, each reported separately so a leak in one
/// class cannot hide behind another.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ResidencyCounts {
    pub programs: usize,
    pub block_words: usize,
    pub persistent_roots: usize,
    /// Live stable cell allocations owned by handles and parked frames.
    pub root_cells: usize,
    pub handles: usize,
    pub parked: usize,
    pub stack_map_links: usize,
    pub static_regions: usize,
    pub descriptor_rows: usize,
    pub callable_rows: usize,
    pub enter_rows: usize,
}

pub struct PreparedMachine<'code> {
    native_domains: HashMap<usize, native_slots::NativeDomainSlots>,
    native_groups:
        HashMap<GroupInstanceId, HashSet<(usize, tidepool_repr::native_code::NativeCodeId)>>,
    programs: Installations<'code>,
    /// The next id [`Self::install`] mints; never decremented.
    next_program: u32,
    /// Programs a caller holds live regardless of reachability
    /// ([`Self::pin`]): the install-to-bind gap, and explicit retention.
    pins: BTreeSet<ProgramId>,
    nursery_bytes: usize,
    /// HaskellValue handles, parked continuations AND resource-scope cancellation
    /// flags for this machine, shared exactly as `PreparedMachine` shares
    /// its own [`ResourceLedger`]. A parked frame ([`Self::park`]) owns its
    /// continuation's root slot as a stowed root until [`Self::take_parked`]
    /// or [`Self::close_realm`]; the rooting receipt
    /// (`stowed_roots_count() == parked_continuations`) holds at every
    /// quiescent point, as on the Core machine.
    pub(super) handles: ResourceLedger,
    /// The one heap shared by every installed program -- see the module doc.
    pub(super) machine: Rc<MachineState>,
    pub(super) vmctx: VMContext,
    pub(super) old_space: Box<OldSpace>,
    /// The descriptor space's one immutable static-region owner. It is set
    /// after the first successful installation and is then shared directly
    /// by collection and non-moving observation.
    static_catalog: Option<Rc<RefCell<tidepool_heap::static_region::StaticRegionCatalog>>>,
    /// Union of every installed program's pinned descriptor layouts, passed
    /// to `retain_prepared`/`promote_prepared` so a promoted value's
    /// transitive graph is covered no matter which program produced the
    /// objects it reaches.
    pub(super) descriptors: Vec<Arc<ObjectDescriptor>>,
    /// One descriptor per constructor identity across every installed
    /// program ([`super::DescriptorInterner`]): later programs compile
    /// against it through [`Self::compile_for_install`], so their `Case`,
    /// enter and observation recognise cells an earlier program built.
    pub(super) interner: super::DescriptorInterner,
    /// Union of every installed program's descriptor registry (constructor
    /// identity/field-representation metadata for non-forcing observation).
    pub(super) descriptor_registry: BTreeMap<usize, DescriptorMetadata>,
    /// Every installed program's owned descriptor headers, inverted for
    /// [`Self::mark_live_programs`]: which program a live object's header
    /// belongs to. [`Self::install`] inserts a program's
    /// `InstalledProgram::owned_headers`; [`Self::retire`] removes them.
    /// Interned/shared headers are never inserted (no single owner), same as
    /// `owned_headers` itself.
    header_owners: HashMap<usize, ProgramId>,
    /// Lifetime totals of the Cranelift work this machine's installs caused:
    /// functions `define_function` accepted, and the machine-code bytes they
    /// occupy. Never decremented, including by retirement -- they answer
    /// "how much code generation did this machine pay for", not "how much
    /// code is live now" (which is `residency()`'s job). A session that
    /// reuses an earlier unit's code shows a small delta per install; one
    /// that regenerates the same reachable program shows the same large
    /// delta every time.
    compiled_functions: u64,
    compiled_code_bytes: u64,
    #[cfg(test)]
    fail_catalog_after_stage: bool,
    /// Static allocation starts mapped to their installed program. The
    /// catalog owns the regions; this is only the reverse owner lookup for a
    /// validated observation hit.
    region_owners: HashMap<usize, ProgramId>,
}

/// Immutable capacity selected when a prepared machine is created. Root
/// storage needs no capacity here: every program brings its own block.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PreparedMachineOptions {
    pub nursery_bytes: usize,
}

/// Per-entry behavior that does not alter the resident machine's capacity.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PreparedCallOptions {
    pub observation_budget: usize,
    pub collect_before_observation: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PreparedHandle {
    raw: ValueHandle,
    rep: RuntimeRep,
}

impl PreparedHandle {
    pub(crate) fn new(raw: ValueHandle, rep: RuntimeRep) -> Self {
        Self { raw, rep }
    }
}

/// See [`PreparedMachine::compile_snapshot`].
pub struct PreparedCompileSnapshot {
    interner: super::DescriptorInterner,
    existing_bytes: Arc<super::static_bytes::PinnedBytes>,
}

impl PreparedCompileSnapshot {
    /// Compile `linked` against this snapshot, exactly as
    /// [`PreparedMachine::compile_for_install`] would have at snapshot
    /// time. No machine access: safe to call off any checkout.
    pub fn compile(
        &mut self,
        linked: &tidepool_repr::execution_schema::LinkedProgram,
    ) -> Result<CompiledProgram, super::CompileError> {
        CompiledProgram::compile_with(linked, &mut self.interner, &self.existing_bytes)
    }
}

/// One completed object owned by this construction scope. The invariant brand
/// prevents transfer to another builder; ownership prevents reuse after consuming.
#[derive(Debug)]
pub struct ManagedNode<'build> {
    node: super::construction::ConstructionNode,
    brand: std::marker::PhantomData<fn(&'build mut ()) -> &'build mut ()>,
}

/// One logical constructor field for incremental managed construction.
#[derive(Debug)]
pub enum ManagedField<'node, 'build> {
    /// Transfer a completed child into this parent. Constructor refusal also
    /// releases its temporary root; no input ownership is returned.
    Node(ManagedNode<'build>),
    /// A reusable DAG edge. The source stays rooted and cannot be consumed
    /// while this borrow is live.
    Borrow(&'node ManagedNode<'build>),
    Scalar([u8; 16]),
    Handle(PreparedHandle),
}

/// Incremental descriptor-authenticated construction under fixed temporary
/// roots. Each completed object is rooted before another collection can run.
/// Obtain a fresh scope through [`PreparedMachine::managed_builder`].
pub struct ManagedBuilder<'build, 'machine, 'code> {
    machine: &'machine mut PreparedMachine<'code>,
    core: super::construction::ConstructionCore,
    sites: HashMap<super::construction::ConstructionNode, SiteDependencies>,
    brand: std::marker::PhantomData<fn(&'build mut ()) -> &'build mut ()>,
}

impl Drop for ManagedBuilder<'_, '_, '_> {
    fn drop(&mut self) {
        self.core.release(&self.machine.machine);
    }
}

impl<'build, 'machine, 'code> ManagedBuilder<'build, 'machine, 'code> {
    fn new(machine: &'machine mut PreparedMachine<'code>) -> Result<Self, ExecutionError> {
        machine.ensure_handle_access()?;
        machine
            .handles
            .try_reserve_handles(1)
            .map_err(|_| runtime_error(&machine.machine, RuntimeError::HeapOverflow))?;
        if unsafe { machine.machine.prepared_old_space() }.is_some() {
            return Err(runtime_error(
                &machine.machine,
                crate::host_fns::bad_pointer(),
            ));
        }
        Ok(Self {
            machine,
            core: super::construction::ConstructionCore::new(0),
            sites: HashMap::new(),
            brand: std::marker::PhantomData,
        })
    }

    pub fn bytes(&mut self, bytes: &[u8]) -> Result<ManagedNode<'build>, ExecutionError> {
        let descriptor = Arc::clone(
            &self
                .machine
                .interner
                .shared_externals()
                .ok_or(ExecutionError::Invariant(
                    "managed builder: no shared byte-array descriptor",
                ))?
                .bytes_array,
        );
        let machine = &self.machine.machine;
        let old_space = &self.machine.old_space;
        let node = self
            .core
            .bytes(
                machine,
                &mut self.machine.vmctx,
                &descriptor,
                bytes,
                |machine, vmctx, extent| collect_on(machine, vmctx, old_space, extent),
            )
            .map_err(|error| match error {
                super::construction::ConstructionError::Runtime(cause) => {
                    runtime_error(machine, cause)
                }
                super::construction::ConstructionError::Operation(error) => error,
                super::construction::ConstructionError::TooLarge(extent) => {
                    super::answer::AnswerBuildError::TooLarge(extent).into()
                }
                super::construction::ConstructionError::Marshal(error) => {
                    super::answer::AnswerBuildError::Wrapper(error).into()
                }
                super::construction::ConstructionError::Storage(error) => {
                    super::answer::AnswerBuildError::Storage(error).into()
                }
            })?;
        Ok(ManagedNode {
            node,
            brand: std::marker::PhantomData,
        })
    }

    pub fn constructor<'node>(
        &mut self,
        host_id: DataConId,
        fields: impl Into<Vec<ManagedField<'node, 'build>>>,
    ) -> Result<ManagedNode<'build>, ExecutionError>
    where
        'build: 'node,
    {
        let fields = fields.into();
        let result = (|| {
            let descriptor = Arc::clone(
                self.machine
                    .interner
                    .by_host(host_id)
                    .map(|(_, descriptor)| descriptor)
                    .ok_or(super::answer::AnswerBuildError::UnknownConstructor(host_id))?,
            );
            let expected = descriptor.payload().logical_to_stored().len();
            if fields.len() != expected {
                return Err(super::answer::AnswerBuildError::FieldCount {
                    host_id,
                    expected,
                    actual: fields.len(),
                }
                .into());
            }
            if descriptor.allocation_alignment() as usize > 8 {
                return Err(super::answer::AnswerBuildError::Alignment {
                    host_id,
                    required: descriptor.allocation_alignment(),
                }
                .into());
            }
            let machine = &self.machine.machine;
            let old_space = &self.machine.old_space;
            let handles = &self.machine.handles;
            let mut sites = SiteDependencies::new();
            for field in &fields {
                match field {
                    ManagedField::Node(node) => {
                        if let Some(retained) = self.sites.get(&node.node) {
                            sites.merge(retained);
                        }
                    }
                    ManagedField::Borrow(node) => {
                        if let Some(retained) = self.sites.get(&node.node) {
                            sites.merge(retained);
                        }
                    }
                    ManagedField::Handle(handle) => {
                        if let Some(entry) = handles.handle(handle.raw) {
                            sites.merge(&entry.sites);
                        }
                    }
                    ManagedField::Scalar(_) => {}
                }
            }
            let node = self
                .core
                .constructor(
                    machine,
                    &mut self.machine.vmctx,
                    &descriptor,
                    fields.len(),
                    &[],
                    |machine, vmctx, extent| collect_on(machine, vmctx, old_space, extent),
                    |core, values| {
                        for (index, field) in fields.iter().enumerate() {
                            values[index] = match field {
                                ManagedField::Node(node) => core
                                    .word(node.node)
                                    .map(|word| DescriptorValue::Managed(word as *mut u8))
                                    .map_err(|_| {
                                        runtime_error(machine, crate::host_fns::bad_pointer())
                                    })?,
                                ManagedField::Borrow(node) => core
                                    .word(node.node)
                                    .map(|word| DescriptorValue::Managed(word as *mut u8))
                                    .map_err(|_| {
                                        runtime_error(machine, crate::host_fns::bad_pointer())
                                    })?,
                                ManagedField::Scalar(bits) => DescriptorValue::Bits(*bits),
                                ManagedField::Handle(handle) => handles
                                    .handle(handle.raw)
                                    .map(|entry| unsafe { entry.slot.current() } as usize)
                                    .filter(|word| *word != 0)
                                    .map(|word| DescriptorValue::Managed(word as *mut u8))
                                    .ok_or_else(|| {
                                        ExecutionError::from(
                                            super::answer::AnswerBuildError::UnknownHandle,
                                        )
                                    })?,
                            };
                        }
                        Ok(())
                    },
                )
                .map_err(|error| match error {
                    super::construction::ConstructionError::Runtime(cause) => {
                        runtime_error(machine, cause)
                    }
                    super::construction::ConstructionError::Operation(error) => error,
                    super::construction::ConstructionError::TooLarge(extent) => {
                        super::answer::AnswerBuildError::TooLarge(extent).into()
                    }
                    super::construction::ConstructionError::Marshal(error) => {
                        super::answer::AnswerBuildError::Field {
                            host_id,
                            index: match &error {
                                DescriptorMarshalError::Representation { index, .. }
                                | DescriptorMarshalError::ManagedReference { index } => *index,
                                _ => 0,
                            },
                            error,
                        }
                        .into()
                    }
                    super::construction::ConstructionError::Storage(error) => {
                        super::answer::AnswerBuildError::Storage(error).into()
                    }
                })?;
            self.sites.insert(node, sites);
            Ok(ManagedNode {
                node,
                brand: std::marker::PhantomData,
            })
        })();
        // Both publication and refusal settle the inputs this operation owns.
        // Borrowed DAG edges keep their roots until their owner is consumed or
        // the scope exits. No collection occurs between publication and release.
        for field in fields {
            if let ManagedField::Node(node) = field {
                self.core
                    .consume(&self.machine.machine, node.node)
                    .map_err(|_| {
                        runtime_error(&self.machine.machine, crate::host_fns::bad_pointer())
                    })?;
                self.sites.remove(&node.node);
            }
        }
        result
    }

    /// The worker representation for one authenticated field. Structural
    /// encoders query only the field they are about to emit, avoiding a
    /// per-node shape allocation for large values.
    pub fn constructor_field_rep(
        &self,
        host_id: DataConId,
        logical_index: usize,
    ) -> Result<Option<RuntimeRep>, ExecutionError> {
        let descriptor = self
            .machine
            .interner
            .by_host(host_id)
            .map(|(_, descriptor)| descriptor)
            .ok_or(super::answer::AnswerBuildError::UnknownConstructor(host_id))?;
        Ok(descriptor
            .logical_field(logical_index)
            .map(|field| match field {
                tidepool_heap::execution_descriptor::DescriptorLogicalField::Void => {
                    RuntimeRep::Void
                }
                tidepool_heap::execution_descriptor::DescriptorLogicalField::Stored {
                    storage,
                    ..
                } => storage.rep(),
            }))
    }

    #[cfg(test)]
    fn temporary_root_metrics(&self) -> (usize, usize) {
        self.core.root_metrics()
    }

    pub fn finish(
        self,
        realm: RealmId,
        root: ManagedNode<'build>,
    ) -> Result<PreparedHandle, ExecutionError> {
        let sites = self.sites.get(&root.node).cloned().unwrap_or_default();
        let source = self
            .core
            .slot(root.node)
            .map_err(|_| runtime_error(&self.machine.machine, crate::host_fns::bad_pointer()))?;
        let source = source.cast::<*mut u8>();
        unsafe {
            self.machine
                .machine
                .install_prepared_old_space(&self.machine.old_space)
        };
        let retained = unsafe {
            self.machine.old_space.retain_prepared(
                &self.machine.machine,
                &mut self.machine.vmctx,
                &[source],
                &self.machine.descriptors,
            )
        };
        self.machine.machine.clear_prepared_old_space();
        let mut retained = retained.map_err(|cause| runtime_error(&self.machine.machine, cause))?;
        let Some(root) = retained.pop().filter(|_| retained.is_empty()) else {
            drop(retained);
            return Err(runtime_error(
                &self.machine.machine,
                crate::host_fns::bad_pointer(),
            ));
        };
        let raw = self.machine.handles.insert_handle_with_sites(
            root,
            realm,
            RuntimeRep::LiftedRef,
            sites,
        );
        Ok(PreparedHandle {
            raw,
            rep: RuntimeRep::LiftedRef,
        })
    }
}

impl PreparedHandle {
    /// The representation this handle was retained with; what an importing
    /// program's declaration must match.
    #[must_use]
    pub fn rep(&self) -> RuntimeRep {
        self.rep
    }

    /// This handle's opaque cross-engine identity, the same `ValueHandle`
    /// a `suspension::ResumeInput::Handle`/`FramedHandle` delivery carries. A
    /// caller that already holds a `PreparedHandle` (a session binding's own
    /// linking handle, a run result) uses this to deliver it by handle
    /// through the ordinary session resume path, rather than reaching into
    /// the machine a second time.
    #[must_use]
    pub fn raw(&self) -> ValueHandle {
        self.raw
    }
}

/// Caller-owned import resolution for [`PreparedMachine::install_program`]:
/// one live [`PreparedHandle`], retained by this same machine, per declared
/// import identity. A declared import whose identity is absent here is
/// [`ExecutionError::UnknownPreparedHandle`], never a silently-skipped slot.
pub type ImportBindings = BTreeMap<SymbolIdentity, PreparedHandle>;

/// Named handles come from the receiving machine. A parcel carries the exact
/// compiled image, so its values already follow the managed import slot order.
enum InstallImports<'a> {
    Handles(&'a ImportBindings),
    Parcel {
        words: &'a [usize],
        reps: &'a [super::evacuation::ParcelRootRep],
        indices: std::ops::Range<usize>,
    },
}

/// [`PreparedMachine::park`]'s policy/evidence bundle -- grouped so the
/// method stays under clippy's argument-count lint alongside the two
/// identity/root parameters (`continuation`, `realm`) and the payload root
/// `park` itself never derives.
#[derive(Clone, Copy)]
pub struct ParkRequest {
    pub principal: PrincipalId,
    pub effect_policy: EffectRunPolicy,
    pub live_payload: LivePayloadPolicy,
    pub evidence: PreparedFrameEvidence,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PreparedInput {
    Scalar(u64),
    Managed(PreparedHandle),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PreparedResult {
    Void,
    Scalar(u64),
    Managed(PreparedHandle),
}

#[derive(Debug)]
pub struct PreparedResultBatch {
    pub values: Vec<PreparedResult>,
    pub collections: u64,
}

/// One constructor layer read without evaluating any field.
///
/// Managed fields are retained as fresh handles. Callable fields remain
/// opaque: inspection never enters them or invokes generated code.
#[derive(Debug)]
pub enum PreparedOuter {
    Constructor {
        identity: DataConId,
        fields: Vec<PreparedResult>,
    },
}

struct CancelScope<'a>(&'a MachineState);

impl Drop for CancelScope<'_> {
    fn drop(&mut self) {
        self.0.clear_cancel_flag();
    }
}

struct TemporaryRoots<'a> {
    machine: &'a MachineState,
    mark: usize,
}

impl Drop for TemporaryRoots<'_> {
    fn drop(&mut self) {
        self.machine.truncate_rust_roots(self.mark);
    }
}

/// Candidate registrations are unpublished until install returns successfully.
/// Undo only registration state: a completed collection may have moved live
/// objects, whose updated roots and nursery cursor must survive rollback.
/// `block` is the candidate program's root block, which the caller keeps
/// alive until this transaction has dropped: every root registered into it
/// is deregistered here before the block can be freed.
struct InstallTransaction<'a, 'code> {
    machine: &'a mut PreparedMachine<'code>,
    blocks: Vec<(*mut u64, usize)>,
    owners: Option<tidepool_heap::gc::raw::OwnersMark>,
    stack_maps: usize,
    /// Nursery cursor after any capacity collection and before candidate
    /// objects. Rollback must not leave unregistered objects in the scan range.
    candidate_alloc_start: Option<*mut u8>,
    provisional_handles: Vec<PreparedHandle>,
    committed: bool,
}

impl Drop for InstallTransaction<'_, '_> {
    fn drop(&mut self) {
        if !self.committed {
            for handle in self.provisional_handles.drain(..) {
                self.machine.release(handle);
            }
            if let Some(start) = self.candidate_alloc_start {
                self.machine.vmctx.alloc_ptr = start;
            }
            let roots: Vec<*mut *mut u8> = self
                .blocks
                .iter()
                .flat_map(|&(block, words)| {
                    (0..words).map(move |slot| {
                        // SAFETY: candidate root blocks outlive this transaction.
                        unsafe { block.add(slot) }.cast::<*mut u8>()
                    })
                })
                .collect();
            self.machine.machine.deregister_persistent_roots(&roots);
            for root in roots {
                unsafe { root.write(std::ptr::null_mut()) };
            }
            while self.machine.machine.stack_map_link_count() > self.stack_maps {
                self.machine.machine.pop_stack_map_registry();
            }
            if let Some(owners) = self.owners.take() {
                self.machine
                    .machine
                    .finish_prepared_descriptor_owners(owners, false);
            } else {
                self.machine.machine.clear_gc_state();
                self.machine.vmctx.alloc_ptr = std::ptr::null_mut();
                self.machine.vmctx.alloc_limit = std::ptr::null_mut();
            }
        } else if let Some(owners) = self.owners.take() {
            self.machine
                .machine
                .finish_prepared_descriptor_owners(owners, true);
        }
        self.machine.machine.end_prepared_call();
    }
}

impl PreparedMachine<'static> {
    /// Create a machine and install `program` as its first program, retaining
    /// its mutable heap, static image, top-table range, descriptor registry
    /// and compiled code until this owner drops (or a later
    /// [`PreparedMachine::install_program`] adds another program alongside
    /// it). Single-program callers use the returned [`ProgramId`] with every
    /// `run_entry*` call.
    pub fn new(
        program: CompiledProgram,
        options: PreparedMachineOptions,
    ) -> Result<(Self, ProgramId), ExecutionError> {
        Self::new_shared(Arc::new(program), options)
    }

    /// As [`Self::new`], reusing immutable code while creating a fresh
    /// installation identity, descriptors, statics, and machine-local roots.
    pub fn new_shared(
        program: Arc<CompiledProgram>,
        options: PreparedMachineOptions,
    ) -> Result<(Self, ProgramId), ExecutionError> {
        let mut machine = Self::empty(options)?;
        let instance = InstanceImage::new(&program)?;
        let id = machine.install(
            ProgramCustody::Shared(program),
            instance,
            InstallImports::Handles(&ImportBindings::new()),
        )?;
        Ok((machine, id))
    }
}

impl<'code> PreparedMachine<'code> {
    /// Temporary compatibility owner for the direct compiled-program API.
    /// Runtime persistence always uses [`PreparedMachine::new`], whose code
    /// custody is owned rather than borrowed.
    pub(crate) fn from_borrowed(
        program: &'code CompiledProgram,
        options: PreparedMachineOptions,
    ) -> Result<(Self, ProgramId), ExecutionError> {
        let mut machine = Self::empty(options)?;
        let instance = InstanceImage::new(program)?;
        let id = machine.install(
            ProgramCustody::Borrowed(program),
            instance,
            InstallImports::Handles(&ImportBindings::new()),
        )?;
        Ok((machine, id))
    }

    /// A machine with no program: nursery, GC state and `vmctx` come into
    /// being with the first install, whichever program that is.
    pub fn empty(options: PreparedMachineOptions) -> Result<Self, ExecutionError> {
        Ok(Self {
            programs: Installations::default(),
            native_domains: HashMap::new(),
            native_groups: HashMap::new(),
            next_program: 0,
            pins: BTreeSet::new(),
            nursery_bytes: options.nursery_bytes,
            handles: ResourceLedger::default(),
            // No heap exists until the first program installs
            // (`MachineState::new` is plain ambient state -- it owns no GC
            // region yet -- and `VMContext::new` merely stores raw pointers,
            // so a null placeholder is sound until `install` fills it in).
            machine: Rc::new(MachineState::new()),
            vmctx: VMContext::new(std::ptr::null_mut(), std::ptr::null()),
            old_space: Box::new(OldSpace::new()),
            static_catalog: None,
            descriptors: Vec::new(),
            descriptor_registry: BTreeMap::new(),
            interner: super::DescriptorInterner::default(),
            header_owners: HashMap::new(),
            region_owners: HashMap::new(),
            compiled_functions: 0,
            compiled_code_bytes: 0,
            #[cfg(test)]
            fail_catalog_after_stage: false,
        })
    }

    /// Lifetime Cranelift functions compiled for this machine's installs.
    /// See the `compiled_functions` field doc for how to read a delta.
    #[must_use]
    pub fn compiled_functions(&self) -> u64 {
        self.compiled_functions
    }

    /// Lifetime machine-code bytes generated for this machine's installs.
    #[must_use]
    pub fn compiled_code_bytes(&self) -> u64 {
        self.compiled_code_bytes
    }

    /// Compile a program to install next on this machine: against this
    /// machine's descriptor interner, so every constructor identity an
    /// installed program already declared resolves to the same descriptor
    /// address the existing cells carry. Each compile owns its root block, so
    /// any number of compiles may be outstanding; every one of them compiles
    /// through a clone of this same machine's interner (an overlay sharing
    /// the machine's tables, so the clone copies nothing already interned),
    /// so at install time
    /// [`super::interner::DescriptorInterner::check_absorb`] finds each declaration
    /// already agreeing with what it staged and keeps the existing `Arc`
    /// rather than minting a second one -- a fresh compile's own external
    /// wrapper descriptors are minted from the same process-wide singleton
    /// (see [`super::interner::ExternalDescriptors`]) as every other
    /// compile, on this machine or any other, so they always agree.
    pub fn compile_for_install(
        &mut self,
        linked: &tidepool_repr::execution_schema::LinkedProgram,
    ) -> Result<CompiledProgram, super::CompileError> {
        let mut staged = self.interner.clone();
        // A cheap `Arc::clone` snapshot of the machine's current permanent
        // literal pool: content it already carries resolves to that same
        // address here, so `Case`, enter and observation recognise a
        // literal an earlier program interned. Any content this program
        // newly needs is minted into its own returned `bytes` view (never
        // mutating this snapshot or the machine's live pool directly);
        // `install` folds it into the live pool once this program actually
        // installs (see `Self::install_staged`).
        let existing_bytes = self.machine.interned_bytes();
        CompiledProgram::compile_with(linked, &mut staged, &existing_bytes)
    }

    /// A snapshot of everything [`Self::compile_for_install`] reads from
    /// live machine state -- the descriptor interner overlay and the
    /// permanent literal pool -- as owned, `Send` data with no reference to
    /// this machine or its checkout. [`PreparedCompileSnapshot::compile`]
    /// then compiles with no further machine access, so it may run after
    /// the checkout that produced this snapshot is released; the caller
    /// installs the result through [`Self::install_program`], whose
    /// `install_staged`/`check_absorb` reconciles this snapshot's interner
    /// against whatever the machine absorbed while the compile was running
    /// off-checkout (see the interner's own overlay-and-absorb doc comment).
    #[must_use]
    pub fn compile_snapshot(&self) -> PreparedCompileSnapshot {
        PreparedCompileSnapshot {
            interner: self.interner.clone(),
            existing_bytes: self.machine.interned_bytes(),
        }
    }

    /// Install one more program on this machine. Its tops live in its own
    /// root block, so no machine-wide capacity is claimed. A transaction
    /// removes candidate roots and metadata on failure. Existing programs
    /// retain their live state, including root updates from any completed
    /// collection.
    /// `imports` resolves every one of `program`'s declared globals by
    /// identity, one live [`PreparedHandle`] retained by THIS machine per
    /// import (an identity absent here is [`ExecutionError::UnknownPreparedHandle`]).
    /// Every import is verified -- handle known, representation matches, and
    /// (when the declaration requires it) the referenced value already
    /// resolves to a settled, evaluated constructor -- before extending the
    /// shared heap. Reservation can relocate live objects before commit.
    pub fn install_program(
        &mut self,
        program: CompiledProgram,
        imports: ImportBindings,
    ) -> Result<ProgramId, ExecutionError> {
        self.install_shared(Arc::new(program), imports)
    }

    /// Install an image this machine did not necessarily compile: an
    /// `ImageRegistry` hit, or any other `Arc<CompiledProgram>` another
    /// machine (on another thread) already installed. Otherwise identical
    /// to [`Self::install_program`] -- same import verification, same
    /// transactional verify/reserve/publish ordering, same descriptor and
    /// static-region folding. Only the code-generation accounting differs:
    /// see [`CompiledProgram::charge_codegen_once`] and the `install` call
    /// site that consults it.
    ///
    /// Each call creates a distinct instance, even when this machine already
    /// runs the same code with another set of imports.
    pub fn install_shared(
        &mut self,
        image: Arc<CompiledProgram>,
        imports: ImportBindings,
    ) -> Result<ProgramId, ExecutionError> {
        let instance = InstanceImage::new(&image)?;
        self.install(
            ProgramCustody::Shared(image),
            instance,
            InstallImports::Handles(&imports),
        )
    }

    /// Match a manifest in one pass over the receiver. Each instance owns
    /// distinct descriptor and static addresses even for identical code.
    /// Both sides keep the Arcs alive throughout this operation.
    pub(super) fn match_instances<'a>(
        &self,
        instances: impl ExactSizeIterator<Item = &'a Arc<InstanceImage>>,
    ) -> Result<Vec<Option<ProgramId>>, ExecutionError> {
        let mut selected = vec![None; instances.len()];
        if selected.is_empty() {
            return Ok(selected);
        }
        let mut requested = HashMap::with_capacity(selected.len());
        for (index, instance) in instances.enumerate() {
            if requested.insert(Arc::as_ptr(instance), index).is_some() {
                return Err(ExecutionError::Invariant("duplicate parcel image instance"));
            }
        }
        for (&id, program) in &self.programs.retained {
            if let Some(index) = requested.remove(&Arc::as_ptr(&program.instance)) {
                program.require_attachment(id)?;
                selected[index] = Some(id);
                if requested.is_empty() {
                    break;
                }
            }
        }
        Ok(selected)
    }

    /// The program whose objects carry `header`, if any program owns it
    /// (interned constructors are shared and ownerless).
    pub(super) fn owner_of_header(&self, header: usize) -> Option<ProgramId> {
        self.header_owners.get(&header).copied()
    }

    /// Owner of a region whose exact static admission already succeeded.
    pub(super) fn owner_of_static_region(&self, start: usize) -> Option<ProgramId> {
        self.region_owners.get(&start).copied()
    }

    /// Read each managed import in the order specified by this exact image.
    pub(super) fn visit_image_imports<'machine>(
        &'machine self,
        id: ProgramId,
        mut visit: impl FnMut(super::evacuation::ParcelRoot, Option<&'machine SiteDependencies>),
    ) -> Result<(Arc<CompiledProgram>, Arc<InstanceImage>), ExecutionError> {
        let installed = self.programs.attached(id)?;
        let image = installed
            .program
            .shared()
            .ok_or(ExecutionError::BorrowedParcelCode)?;
        let compiled = installed.program.get();
        for slot in compiled.managed_imports() {
            let word = installed
                .roots
                .read(slot.slot)
                .map_err(|cause| runtime_error(&self.machine, cause))?;
            let root = super::evacuation::ParcelRoot::new(word as usize, slot.rep)?;
            visit(root, installed.sites.get(&slot.slot));
        }
        Ok((image, Arc::clone(&installed.instance)))
    }

    fn native_export(&self, handle: PreparedHandle) -> Option<ExactExport<'_>> {
        let (program, binding) = self.handles.native_export(handle.raw)?;
        let source = self.programs.attached(program).ok()?;
        Some(ExactExport {
            image: source.program.get(),
            environment: &source.environment,
            binding,
        })
    }

    fn install(
        &mut self,
        program: ProgramCustody<'code>,
        instance: Arc<InstanceImage>,
        imports: InstallImports<'_>,
    ) -> Result<ProgramId, ExecutionError> {
        self.machine
            .begin_prepared_call()
            .map_err(ExecutionError::Runtime)?;
        let owners = self.machine.mark_prepared_descriptor_owners();
        let stack_maps = self.machine.stack_map_link_count();
        let roots = RootWords::new(program.get().root_words)?;
        let environment = Box::new(InstallationEnvironment {
            roots: roots.as_mut_ptr(),
            descriptors: instance.descriptor_words.as_ptr(),
        });
        let block = (roots.as_mut_ptr(), roots.len());
        let mut transaction = InstallTransaction {
            machine: self,
            blocks: vec![block],
            owners,
            stack_maps,
            candidate_alloc_start: None,
            provisional_handles: Vec::new(),
            committed: false,
        };
        let staged = transaction.machine.install_staged(
            program.get(),
            &instance,
            imports,
            &roots,
            &mut transaction.candidate_alloc_start,
        );
        // Acquire the shared owner while the install transaction can still
        // roll descriptors and the candidate static region back. A failed
        // borrow must never commit metadata whose program custody will drop.
        let catalog = if staged.is_ok() {
            transaction.machine.install_catalog_after_stage()
        } else {
            Ok(None)
        };
        if staged.is_ok() && catalog.is_ok() {
            transaction
                .machine
                .commit_install_metadata(program.get(), &instance, &environment);
        }
        transaction.committed = staged.is_ok() && catalog.is_ok();
        // Rollback (if any) deregisters the candidate block's roots while
        // `program` still owns the block.
        drop(transaction);
        let (statics, sites) = staged?;
        if let Some(catalog) = catalog? {
            self.static_catalog = Some(catalog);
        }
        let compiled = program.get();
        let image_instance = compiled.image_instance_id();
        // Shared descriptors (interned constructors, external wrappers) have
        // no owner; retiring this program leaves them.
        let shared: HashSet<usize> = compiled
            .interned_constructors
            .iter()
            .map(|(_, descriptor)| descriptor.initial_header_word())
            .chain(compiled.externals.headers())
            .collect();
        let owned_headers: Vec<usize> = instance
            .descriptors
            .iter()
            .map(|descriptor| descriptor.initial_header_word())
            .filter(|header| !shared.contains(header))
            .collect();
        // Codegen is charged to whichever install is first to pay for it --
        // the machine that actually compiled this image, whether that
        // happened here or on another machine that installed it earlier and
        // handed it here as a `Shared` `Arc`. A shared install adds 0 to
        // this machine's own lifetime counters, matching the field docs on
        // `compiled_functions`/`compiled_code_bytes` ("how much code
        // generation did THIS machine pay for").
        if compiled.charge_codegen_once() {
            self.compiled_functions += compiled.pipeline.functions_defined();
            self.compiled_code_bytes += compiled.pipeline.code_bytes();
        }
        let id = ProgramId(self.next_program);
        self.next_program += 1;
        self.header_owners
            .extend(owned_headers.iter().map(|&header| (header, id)));
        if !statics.is_empty() {
            self.region_owners.insert(statics.address_range().start, id);
        }
        self.programs.retained.insert(
            id,
            InstalledProgram {
                attachment: RootAttachment::Attached,
                program,
                instance,
                roots,
                environment,
                statics,
                owned_headers,
                sites,
            },
        );
        tracing::info!(target: "tidepool_codegen::image_install", image_instance, process_id = std::process::id(), machine_owner = self as *const Self as usize, program = id.0, outcome = "machine_published", "native image install");
        Ok(id)
    }

    fn bind_instance_imports(
        &self,
        compiled: &CompiledProgram,
        mut imports: InstallImports<'_>,
        block: &RootWords,
    ) -> Result<BTreeMap<usize, SiteDependencies>, ExecutionError> {
        let mut sites = BTreeMap::new();
        let mut evaluated_checks: Vec<(usize, &super::plan::ImportSlot)> = Vec::new();
        for slot in &compiled.import_slots {
            if let Some(literal) = &slot.literal {
                block.write(slot.slot, literal.as_ptr() as u64)?;
                continue;
            }
            let require_rep = |rep| {
                if rep != slot.rep {
                    return Err(ExecutionError::ImportShape {
                        identity: Box::new(slot.identity.clone()),
                        expected: ImportShapeFact::Representation(slot.rep),
                        found: ImportShapeFact::Representation(rep),
                    });
                }
                Ok(())
            };
            let pointer = match &mut imports {
                InstallImports::Handles(bindings) => {
                    let handle = bindings
                        .get(&slot.identity)
                        .ok_or(ExecutionError::UnknownPreparedHandle)?;
                    require_rep(handle.rep)?;
                    let entry = self
                        .handles
                        .handle(handle.raw)
                        .ok_or(ExecutionError::UnknownPreparedHandle)?;
                    if !entry.sites.is_empty() {
                        sites.insert(slot.slot, entry.sites.clone());
                    }
                    unsafe { entry.slot.current() as usize }
                }
                InstallImports::Parcel {
                    words,
                    reps,
                    indices,
                } => {
                    let index = indices.next().ok_or(ExecutionError::Invariant(
                        "import_parcel: missing managed import",
                    ))?;
                    require_rep(reps[index].runtime_rep())?;
                    words[index]
                }
            };
            if pointer == 0 {
                return Err(ExecutionError::UnknownPreparedHandle);
            }
            if slot.required_evaluated {
                evaluated_checks.push((pointer, slot));
            }
            block.write(slot.slot, pointer as u64)?;
        }
        // Pass 2, one observation heap built only if some verified import
        // actually needs the evaluatedness check -- most installs need no
        // heap read at all.
        if !evaluated_checks.is_empty() {
            let heap = self.observation_heap()?;
            for (pointer, slot) in evaluated_checks {
                if !heap.resolves_to_whnf_value(pointer)? {
                    return Err(ExecutionError::ImportShape {
                        identity: Box::new(slot.identity.clone()),
                        expected: ImportShapeFact::Evaluated(true),
                        found: ImportShapeFact::Evaluated(false),
                    });
                }
            }
        }

        match imports {
            InstallImports::Handles(bindings) => {
                bind_exact_imports(compiled, block, |_, slot| {
                    self.native_export(*bindings.get(&slot.identity)?)
                })?;
            }
            InstallImports::Parcel { indices, .. } => {
                if !indices.is_empty() {
                    return Err(ExecutionError::Invariant(
                        "import_parcel: extra managed import",
                    ));
                }
            }
        }
        Ok(sites)
    }

    fn install_staged(
        &mut self,
        compiled: &CompiledProgram,
        instance: &InstanceImage,
        imports: InstallImports<'_>,
        block: &RootWords,
        candidate_alloc_start: &mut Option<*mut u8>,
    ) -> Result<(Arc<StaticRegion>, BTreeMap<usize, SiteDependencies>), ExecutionError> {
        if tracing::enabled!(target: "tidepool_codegen::constructor_custody", tracing::Level::TRACE)
        {
            for (declaration, descriptor) in &compiled.interned_constructors {
                if declaration.identity.symbol.occurrence == "RunRequest"
                    || declaration.identity.family.symbol.occurrence == "AgentProtocol"
                    || declaration.host_id == tidepool_repr::DataConId(18347625841861181856)
                {
                    let existing = self.interner.by_host(declaration.host_id);
                    tracing::trace!(
                        target: "tidepool_codegen::constructor_custody",
                        machine = self as *const Self as usize,
                        source = ?compiled.certified_source,
                        declaration = ?declaration,
                        descriptor = Arc::as_ptr(descriptor) as usize,
                        strong = Arc::strong_count(descriptor),
                        existing = ?existing.map(|(known, value)| (
                            known, Arc::as_ptr(value) as usize, Arc::strong_count(value))),
                        "constructor custody"
                    );
                }
            }
        }
        // A constructor identity this machine already shares must be
        // declared identically, with the same descriptor, by the incoming
        // program; otherwise nothing is absorbed and nothing else happens.
        // Validate only: the machine's interner is extended at the very end,
        // after every fallible step, so a refused install leaves it as is.
        self.interner
            .check_absorb(compiled.constructor_declarations())?;

        // Fill the private block before any collection. Check every handle
        // and representation before asking for an observation heap, which
        // doesn't exist yet on the first install.
        let sites = self.bind_instance_imports(compiled, imports, block)?;
        let statics = Arc::clone(&instance.statics);
        let heap_tops: HashSet<_> = instance.heap_top_specs.iter().map(|spec| spec.id).collect();
        for (&id, &slot) in &compiled.top_slots {
            if heap_tops.contains(&id) {
                continue;
            }
            let value = statics
                .entry(id)
                .or_else(|| {
                    compiled
                        .byte_tops
                        .get(&id)
                        .map(|bytes| bytes.as_ptr() as usize)
                })
                .ok_or(ExecutionError::MissingEntry(id))?;
            block.write(slot, value as u64)?;
        }

        let heap_reserve = heap_top_extent(&instance.heap_top_specs)?;
        // A heap top can capture an import. Publish its traced slot before
        // reserving space so initialization reads the post-collection address.
        for slot in compiled.managed_imports() {
            let root = block
                .slot_address(slot.slot)
                .ok_or(ExecutionError::UnknownPreparedHandle)?;
            self.machine.register_persistent_root(root);
        }
        let base = self.reserve_heap_tops([(compiled, instance)], heap_reserve)?;
        *candidate_alloc_start = Some(base);
        let heap_used = initialize_heap_tops(
            base,
            heap_reserve,
            &instance.heap_top_specs,
            &compiled.top_slots,
            block,
            &statics,
            &compiled.byte_tops,
            &compiled.bytes,
            &compiled.import_slots,
        )
        .map_err(|cause| runtime_error(&self.machine, cause))?;
        self.vmctx.alloc_ptr = unsafe { base.add(heap_used) };

        // Heap tops persist with the machine. They must not share the
        // run-scoped registry that a call frame truncates on native unwind.
        for spec in &instance.heap_top_specs {
            if let Some(root) = compiled
                .top_slots
                .get(&spec.id)
                .and_then(|&slot| block.slot_address(slot))
            {
                self.machine.register_persistent_root(root);
            }
        }

        Ok((statics, sites))
    }

    /// From the returned cursor until commit or rollback, the caller owns
    /// a contiguous range. All layouts must be registered before collection.
    fn reserve_heap_tops<'a>(
        &mut self,
        images: impl IntoIterator<Item = (&'a CompiledProgram, &'a InstanceImage)>,
        reserve: usize,
    ) -> Result<*mut u8, ExecutionError> {
        // Retirement can empty the program table without freeing the nursery.
        let first = self.machine.gc_active_range().is_none();
        for (index, (image, instance)) in images.into_iter().enumerate() {
            if first && index == 0 {
                let nursery = try_words(
                    self.nursery_bytes
                        .max(reserve)
                        .div_ceil(std::mem::size_of::<u64>()),
                )?;
                self.machine
                    .set_stack_map_registry(&image.pipeline.stack_maps);
                self.machine
                    .install_prepared_buffer_with_static_region(
                        nursery,
                        instance.descriptors.clone(),
                        Some(Arc::clone(&instance.statics)),
                    )
                    .map_err(|cause| runtime_error(&self.machine, cause))?;
            } else {
                self.machine
                    .push_stack_map_registry(&image.pipeline.stack_maps);
                self.machine
                    .extend_prepared_descriptors(
                        instance.descriptors.clone(),
                        Arc::clone(&instance.statics),
                    )
                    .map_err(|cause| runtime_error(&self.machine, cause))?;
            }
        }

        if first {
            let (start, size) = self
                .machine
                .gc_active_range()
                .ok_or(ExecutionError::Invariant(
                    "installation created no active nursery",
                ))?;
            self.vmctx.alloc_ptr = start;
            self.vmctx.alloc_limit = start.wrapping_add(size);
            self.vmctx.machine_state = Rc::as_ptr(&self.machine).cast_mut();
        } else {
            let (used, size) = self.installation_cursor()?;
            if crate::host_fns::can_install_without_collection(used, size, reserve) {
                // The collector polls before tracing. Preserve that exact
                // allocation safepoint even for images without heap tops.
                let status = self
                    .machine
                    .poll_prepared(crate::prepared_control::PreparedSafepoint::Allocation);
                if status != CallStatus::Success {
                    return Err(runtime_error_for_status(&self.machine, status));
                }
                return Ok(self.vmctx.alloc_ptr);
            }
            collect_on(&self.machine, &mut self.vmctx, &self.old_space, reserve)?;
        }
        let (used, size) = self.installation_cursor()?;
        if reserve > size - used {
            return Err(runtime_error(&self.machine, RuntimeError::HeapOverflow));
        }
        Ok(self.vmctx.alloc_ptr)
    }

    fn installation_cursor(&self) -> Result<(usize, usize), ExecutionError> {
        let invalid = || runtime_error(&self.machine, crate::host_fns::bad_pointer());
        let (start, size) = self.machine.gc_active_range().ok_or_else(invalid)?;
        let used = (self.vmctx.alloc_ptr as usize)
            .checked_sub(start as usize)
            .filter(|used| *used <= size && used.is_multiple_of(8))
            .ok_or_else(invalid)?;
        if self.vmctx.alloc_limit != start.wrapping_add(size)
            || !std::ptr::eq(self.vmctx.machine_state, Rc::as_ptr(&self.machine))
        {
            return Err(invalid());
        }
        Ok((used, size))
    }

    /// All fallible staging and static-catalog acquisition has completed.
    /// Raw dispatch pointers join the machine only while their candidate
    /// code, environment and descriptor owner are certain to survive.
    fn commit_install_metadata(
        &mut self,
        compiled: &CompiledProgram,
        instance: &InstanceImage,
        environment: &InstallationEnvironment,
    ) {
        // Interned constructor layouts are shared by every program that
        // declares them and are never retired, so union by header identity:
        // a plain extend would grow this list by each install's shared
        // layouts forever, and promotion and compaction walk all of it.
        // `descriptor_registry` is keyed by exactly the headers of
        // `descriptors` (every program registers each descriptor it lists,
        // and retirement removes the same owned set from both), so it is the
        // membership index; consult it before this program's rows join it.
        debug_assert_eq!(self.descriptors.len(), self.descriptor_registry.len());
        let registry = &self.descriptor_registry;
        self.descriptors.extend(
            instance
                .descriptors
                .iter()
                .filter(|descriptor| !registry.contains_key(&descriptor.initial_header_word()))
                .cloned(),
        );
        self.descriptor_registry.extend(
            instance
                .descriptor_registry
                .iter()
                .map(|(&k, v)| (k, v.clone())),
        );

        self.machine.register_prepared_constructors(
            instance
                .descriptor_registry
                .iter()
                .filter_map(|(&header, metadata)| match &metadata.meaning {
                    super::DescriptorMeaning::Constructor(observation) => {
                        Some((header, observation.identity))
                    }
                    _ => None,
                }),
        );
        // Last step: register this program's cross-program call/enter
        // resolution entries. Nothing after this point can fail, so no
        // rollback path needs to touch these registrations.
        self.machine.register_prepared_entries(
            (environment as *const InstallationEnvironment).cast(),
            compiled.callables.iter().map(|c| {
                (
                    instance.header(c.header),
                    c.signature.clone(),
                    compiled.pipeline.get_function_ptr(c.function),
                )
            }),
            compiled.thunk_entries.iter().map(|&(header, function)| {
                (
                    instance.header(header),
                    compiled.pipeline.get_function_ptr(function),
                )
            }),
        );

        self.interner.commit_absorb(&compiled.interned_constructors);
        self.interner.commit_externals(&compiled.externals);
        // Fold this program's own literal view into the one permanent
        // machine-wide pool. A compile against this same machine's
        // `interned_bytes()` snapshot (`compile_for_install`) already
        // reused every address the machine already had, so this is a cheap
        // no-op union for content already shared; a standalone
        // `CompiledProgram::compile` (no machine involved) contributes its
        // own freshly minted addresses here for the first time. Placed
        // last, alongside the other commits above, because nothing here can
        // fail -- but the choice is not load-bearing: every entry absorbed
        // is an `Arc<[u8]>` this `CompiledProgram` already owns, so even a
        // failed install earlier in this function could not have left a
        // dangling address, only (harmlessly) an uninstalled program's
        // literals never reaching the pool at all.
        self.machine.absorb_interned_bytes(&compiled.bytes);
    }

    fn install_catalog_after_stage(
        &self,
    ) -> Result<
        Option<Rc<RefCell<tidepool_heap::static_region::StaticRegionCatalog>>>,
        ExecutionError,
    > {
        #[cfg(test)]
        if self.fail_catalog_after_stage {
            return Err(ExecutionError::Invariant("injected static catalog failure"));
        }
        if self.static_catalog.is_some() {
            Ok(None)
        } else {
            self.machine
                .prepared_static_catalog()
                .map(Some)
                .map_err(|error| runtime_error(&self.machine, error))
        }
    }

    // --- residency: pins, quiescence, major collection, retirement --------

    /// Hold `program` live until [`Self::unpin`], whatever reaches it. This
    /// closes the host's install-to-first-binding gap. Native-instance handles
    /// independently retain their defining program for their own lifetime.
    pub fn pin(&mut self, program: ProgramId) -> Result<(), ExecutionError> {
        self.programs.attached(program)?;
        self.pins.insert(program);
        Ok(())
    }

    /// Release a pin. `false` if it was not held.
    pub fn unpin(&mut self, program: ProgramId) -> bool {
        self.pins.remove(&program)
    }

    /// Prove the machine is quiescent (see [`Quiescent`]). A typed refusal
    /// otherwise: a major collection or retirement must never run while
    /// generated frames, temporary roots or an observation borrow could be
    /// looking at what it moves or frees.
    pub fn quiesce(&self) -> Result<Quiescent, ExecutionError> {
        if self.machine.disposition() != MachineDisposition::Reusable {
            return Err(self.machine.last_failure().map_or(
                ExecutionError::Invariant(
                    "quiesce: machine is not Reusable but no failure was recorded",
                ),
                ExecutionError::Runtime,
            ));
        }
        if self.machine.rust_roots_len() != 0
            || unsafe { self.machine.prepared_old_space() }.is_some()
            || self.machine.gc_active_range().is_none()
            || self.machine.native_stack.borrow().is_some()
        {
            return Err(ExecutionError::NotQuiescent);
        }
        Ok(Quiescent(()))
    }

    /// The residency counters at this quiescent point.
    #[must_use]
    pub fn residency(&self) -> ResidencyCounts {
        let (callable_rows, enter_rows) = self.machine.prepared_entry_rows();
        ResidencyCounts {
            programs: self.programs.retained.len(),
            block_words: self
                .programs
                .retained
                .values()
                .map(|installed| installed.roots.len())
                .sum(),
            persistent_roots: self.machine.persistent_roots_count(),
            root_cells: self.machine.root_cells_live(),
            handles: self.handle_count(),
            parked: self.parked_count(),
            stack_map_links: self.machine.stack_map_link_count(),
            static_regions: self
                .static_catalog
                .as_ref()
                .map_or(0, |catalog| catalog.borrow().len()),
            descriptor_rows: self.descriptor_registry.len(),
            callable_rows,
            enter_rows,
        }
    }

    /// Live prepared old-space bytes right now -- the same figure
    /// [`Self::collect_major`] reads into `RetirementReceipt::old_bytes`,
    /// but callable at any point rather than only right after a completed
    /// collection. `residency().block_words` only grows with installs (root
    /// blocks are never shrunk in place), so it cannot see promotion that
    /// happens between installs; this reads the old space's own live byte
    /// count instead.
    #[must_use]
    pub fn old_bytes_live(&self) -> usize {
        self.old_space.prepared_bytes_used()
    }

    /// Mark the live programs and retire the rest.
    ///
    /// A program is live when the mark reaches it from a handle, a parked
    /// frame (its evidence owner and runner included), a native-instance
    /// handle's defining program, a pin, or a live
    /// program's root block: through a live object whose header is a
    /// descriptor the program owns, or a reference into its static image
    /// (lifetime contract decision 1). The mark is non-moving and forces
    /// nothing; ordinary collection runs first so it sees a compact nursery.
    /// A program's own literal-bytes storage is no longer a liveness edge
    /// (edge (c)): every literal is interned into the one permanent
    /// machine-wide pool at install (see
    /// `crate::machine_state::MachineState::absorb_interned_bytes`), so a
    /// program with no other root is retired exactly like one with none.
    ///
    /// Retirement is split around the collectors (decision 7): every
    /// unreachable program's block roots are detached first, so one ordinary
    /// collection drops the nursery objects only those blocks reached, and
    /// compaction then drops their old objects in the same pass. A second
    /// ordinary collection drops nursery objects that only a now-compacted
    /// dead old object remembered. Every step that can fail runs while every
    /// descriptor is still installed. Defer retiring programs still needed
    /// by a nursery survivor or remembered slot. Further collections must
    /// be able to validate every nursery start, old header and static
    /// pointer they reach. The runtime drains the release receipt.
    pub fn collect_major(&mut self, token: Quiescent) -> Result<RetirementReceipt, ExecutionError> {
        drop(token);
        // Re-check: the token proves the caller went through the gate, and
        // nothing may have changed between the two calls.
        let still_quiescent = self.quiesce()?;
        collect_on(&self.machine, &mut self.vmctx, &self.old_space, 0)?;
        let live = self.mark_live_programs(ProgramRoots::Machine)?;
        let retiring: BTreeSet<ProgramId> = self
            .programs
            .retained
            .keys()
            .copied()
            .filter(|id| !live.contains(id))
            .collect();
        let mut receipt = RetirementReceipt::default();
        // 1. Detach, then collect: the nursery keeps nothing only a
        //    retiring block reached.
        self.detach_roots(retiring.iter().copied());
        if !retiring.is_empty() {
            collect_on(&self.machine, &mut self.vmctx, &self.old_space, 0)?;
        }
        // Compaction commits before any metadata is released: every
        // descriptor a nursery or old object may carry is still installed.
        receipt.compacted_bytes = self.compact_old_space(&still_quiescent)?.reclaimed_bytes;
        let mut releasing = retiring;
        if !releasing.is_empty() {
            collect_on(&self.machine, &mut self.vmctx, &self.old_space, 0)?;
            // No execution intervenes. Detachment only drops edges and the
            // collectors only move objects or shorten indirection chains.
            // The machine roots therefore cannot reach a *new* program.
            // Only nursery survivors and remembered targets may reach
            // additional owners. Reuse program membership, never
            // object addresses from before the copying collections.
            let still_needed = self.mark_live_programs(ProgramRoots::Survivors { live })?;
            releasing.retain(|id| {
                let deferred = still_needed.contains(id);
                if deferred {
                    receipt.deferred.push(*id);
                }
                !deferred
            });
            // `release_metadata` fails only on these, so check them once
            // before the first descriptor leaves.
            self.machine
                .check_prepared_descriptor_space()
                .map_err(|cause| runtime_error(&self.machine, cause))?;
        }
        // Filter the shared descriptor vector once for the settled retirement
        // batch. Deferred programs still own every header they need.
        let retired_headers: HashSet<_> = releasing
            .iter()
            .flat_map(|id| self.programs.retained[id].owned_headers.iter().copied())
            .collect();
        if !retired_headers.is_empty() {
            self.descriptors
                .retain(|descriptor| !retired_headers.contains(&descriptor.initial_header_word()));
        }
        // 2-8. Nothing below can fail.
        for id in releasing {
            receipt.block_words += self.release_metadata(id);
            receipt.programs.push(id);
        }
        receipt.old_bytes = self.old_space.prepared_bytes_used();
        self.assert_rooting_receipt();
        Ok(receipt)
    }

    /// Every attached block is already registered with the collector.
    /// Detachment above removed exactly the retiring block roots.
    fn compact_old_space(
        &mut self,
        _quiescent: &Quiescent,
    ) -> Result<crate::old_space::PreparedCompactionStats, ExecutionError> {
        // SAFETY: the token proves no generated frame, temporary root or
        // observation borrow exists; machine, vmctx and old space are this
        // machine's own, installed for the whole call.
        unsafe {
            self.old_space
                .compact_prepared(&self.machine, &mut self.vmctx, &self.descriptors)
        }
        .map_err(|cause| runtime_error(&self.machine, cause))
    }

    /// Close a set of program owners under managed edges, call sites and
    /// newly reached programs' root blocks. The first mark starts from
    /// machine roots. The second extends that result from the remaining
    /// nursery and remembered targets without reseeding machine roots.
    ///
    /// `header_owners` and `region_owners` are machine fields maintained
    /// incrementally by [`Self::install`]/[`Self::retire`], not rebuilt here:
    /// a collection touches only the programs whose liveness this worklist
    /// actually needs to snapshot, not every installed program's bookkeeping.
    fn mark_live_programs(
        &self,
        roots: ProgramRoots,
    ) -> Result<BTreeSet<ProgramId>, ExecutionError> {
        let (heap, nursery_base, nursery_starts) = self.observation_heap_and_starts()?;

        let mut program_work = Vec::new();
        let mark_program = |id, live: &mut BTreeSet<_>, work: &mut Vec<_>| {
            if live.insert(id) {
                work.push(id);
            }
        };
        let mut site_visitor = tidepool_repr::shared_union::SharedUnionVisitor::new();
        let (mut live, mut work) = match roots {
            ProgramRoots::Machine => {
                let mut live = BTreeSet::new();
                for id in &self.pins {
                    mark_program(*id, &mut live, &mut program_work);
                }
                for id in self.handles.native_instance_programs() {
                    mark_program(id, &mut live, &mut program_work);
                }
                site_visitor.visit_many(
                    self.handles
                        .site_dependency_roots()
                        .map(SiteDependencies::graph),
                    |sites| {
                        for site in sites {
                            mark_program(site.owner(), &mut live, &mut program_work);
                        }
                    },
                );
                let mut work: Vec<usize> = self
                    .handles
                    .handle_slots()
                    .map(|slot| unsafe { slot.current() } as usize)
                    .collect();
                for (root, evidence) in self.handles.frame_roots() {
                    work.push(unsafe { root.read() } as usize);
                    if let Some(evidence) = evidence {
                        mark_program(evidence.reply.owner(), &mut live, &mut program_work);
                        if let Some(owner) = evidence.reply.site_owner() {
                            mark_program(owner, &mut live, &mut program_work);
                        }
                        mark_program(evidence.runner, &mut live, &mut program_work);
                    }
                }
                (live, work)
            }
            ProgramRoots::Survivors { live } => {
                let mut work = Vec::new();
                // A retained boxed-array slot may point directly into old space
                // or a static region. Snapshot only after compaction has removed
                // the slots belonging to dead arenas.
                let mut remembered = Vec::new();
                self.machine.extend_remembered_slots(&mut remembered);
                // SAFETY: the collector's remaining slots are valid until their
                // owners retire. This quiescent trace cannot move or release them.
                work.extend(
                    remembered
                        .into_iter()
                        .map(|slot| unsafe { slot.read() } as usize),
                );
                for (index, bits) in nursery_starts.iter().enumerate() {
                    let mut bits = *bits;
                    while bits != 0 {
                        let word = index * 64 + bits.trailing_zeros() as usize;
                        work.push(nursery_base + word * std::mem::size_of::<u64>());
                        bits &= bits - 1;
                    }
                }
                (live, work)
            }
        };
        let mut visited: HashSet<usize> = HashSet::new();
        loop {
            if let Some(id) = program_work.pop() {
                if let Some(installed) = self.programs.retained.get(&id) {
                    site_visitor.visit_many(
                        installed.sites.values().map(SiteDependencies::graph),
                        |sites| {
                            for site in sites {
                                mark_program(site.owner(), &mut live, &mut program_work);
                            }
                        },
                    );
                    // Only managed words participate. An exact call's code and
                    // environment have the lifetime of the traced import.
                    for slot in installed.program.get().root_slots() {
                        let word = installed
                            .roots
                            .read(slot)
                            .map_err(|cause| runtime_error(&self.machine, cause))?;
                        work.push(word as usize);
                    }
                }
                continue;
            }
            let Some(word) = work.pop() else {
                break;
            };
            if word == 0 || !visited.insert(tidepool_heap::managed_reference::untag(word)) {
                continue;
            }
            let reached = match heap.trace_step(word, |child| work.push(child))? {
                super::observe::Traced::Static { region_start } => {
                    Some(self.region_owners.get(&region_start).copied().ok_or(
                        ExecutionError::Invariant(
                            "mark_live_programs: a static hit named a region index outside the \
                             observation heap's own region list",
                        ),
                    )?)
                }
                super::observe::Traced::Object { header } => {
                    self.header_owners.get(&header).copied()
                }
            };
            if let Some(program) = reached {
                mark_program(program, &mut live, &mut program_work);
            }
        }
        Ok(live)
    }

    /// Remove the batch from the persistent registry in one pass. Blocks
    /// and static images are never mutated by the heap-field barrier. Clear
    /// even non-root words so detached metadata retains no old environment.
    fn detach_roots(&mut self, retiring: impl IntoIterator<Item = ProgramId>) {
        let mut roots = Vec::new();
        for id in retiring {
            let installed = self
                .programs
                .retained
                .get_mut(&id)
                .expect("retirement selects from this machine's installed programs");
            if matches!(installed.attachment, RootAttachment::Detached) {
                continue;
            }
            installed.attachment = RootAttachment::Detached;
            roots.extend(installed.program.get().root_slots().map(|slot| {
                installed
                    .roots
                    .slot_address(slot)
                    .expect("registered installation slot")
            }));
            installed.roots.clear();
            self.invalidate_world_native_group(GroupInstanceId::from(id));
        }
        self.machine.deregister_persistent_roots(&roots);
    }

    /// Retirement steps 2-8 for one detached program no heap object names:
    /// release its rows, descriptors, stack maps, statics and code; returns
    /// the root-block words freed. Infallible: the caller checked the
    /// descriptor space is installed, and an unknown id releases nothing.
    fn release_metadata(&mut self, id: ProgramId) -> usize {
        let Some(installed) = self.programs.retained.remove(&id) else {
            return 0;
        };
        self.pins.remove(&id);
        let compiled = installed.program.get();
        let block = &installed.roots;
        // 2. Call and enter rows.
        self.machine
            .retire_prepared_entries(&installed.owned_headers);
        // 3. Descriptor rows and the descriptor space: only what this program
        //    owned; interned constructors stay shared.
        for header in &installed.owned_headers {
            self.descriptor_registry.remove(header);
            self.header_owners.remove(header);
        }
        self.machine
            .retire_prepared_constructors(&installed.owned_headers);
        self.machine
            .retire_prepared_descriptors(&installed.owned_headers, &installed.statics);
        // 4. Stack maps, by identity.
        self.machine
            .remove_stack_map_registry(&compiled.pipeline.stack_maps);
        // 5. Static region. This program's own literal bytes are NOT
        //    removed from the machine's permanent pool: they are interned
        //    forever (see `MachineState::absorb_interned_bytes`), since
        //    another still-installed program's code may share the same
        //    address and, unlike a static region, an interned literal
        //    cannot be proven ownerless by header identity alone.
        self.region_owners
            .remove(&installed.statics.address_range().start);
        // 6-8. The block, the receipt entry and the code go with `installed`.
        block.len()
    }

    #[must_use]
    pub fn disposition(&self) -> MachineDisposition {
        self.machine.disposition()
    }

    /// The machine latch: the first integrity failure, if any. A reusable
    /// failure (cancellation, a language error, an unresolved cross-program
    /// callee) is reported by the call that hit it and never latches here,
    /// so this is `None` on a reusable machine whatever its calls did.
    #[must_use]
    pub fn failure(&self) -> Option<MachineFailure> {
        self.machine.last_failure()
    }

    /// Number of value handles this machine currently retains. Diagnostic
    /// surface only, mirroring `JitMachine::value_handle_count`: it exists so
    /// a caller can confirm every retained `PreparedHandle` was released.
    #[must_use]
    pub fn handle_count(&self) -> usize {
        self.handles.counts().value_handles
    }

    /// Release one retained managed result. Unknown or foreign values do not
    /// expose a slot and therefore cannot affect a later entry. A handle from
    /// a genuinely different `PreparedMachine` is rejected here: `ValueHandle`
    /// ids are process-unique, so this machine's ledger simply never saw it
    /// minted (see the module doc).
    pub fn release(&mut self, handle: PreparedHandle) -> bool {
        let Some(entry) = self.handles.take_handle(handle.raw) else {
            return false;
        };
        drop(entry);
        true
    }

    /// [`Self::release`], but by the bare cross-engine [`ValueHandle`] id
    /// rather than a rep-carrying [`PreparedHandle`] -- `take_handle` never
    /// needed the rep (see [`Self::release`]'s body), so a caller holding
    /// only the raw id (a dropped [`crate::suspension::RootCustody`]'s
    /// deferred cleanup, the one case that crosses the runtime session
    /// boundary without its `PreparedHandle` wrapper) can still release it.
    /// Mirrors `PreparedMachine::discard_handle` minus that machine's
    /// immediate `collect_retired_storage` call: the prepared route reclaims
    /// retired storage only at its own quiescent boundary
    /// (`PreparedEngine::quiesce_and_collect`), never inline on release.
    pub fn discard_handle(&mut self, handle: ValueHandle) -> bool {
        let Some(entry) = self.handles.take_handle(handle) else {
            return false;
        };
        drop(entry);
        true
    }

    /// Move a live handle to another runtime resource scope; the root and the
    /// handle id are unchanged. `false` for a handle this machine never
    /// minted or already released.
    pub fn rehome_handle(&mut self, handle: ValueHandle, owner: RealmId) -> bool {
        self.handles.rehome_handle(handle, owner)
    }

    /// Select cancellation for the owning invocation. Native entry, resume and
    /// observation sample this flag alongside their resource scope's flag.
    /// Clearing this selection never resets either flag.
    pub fn set_invocation_cancel(&mut self, cancel: Option<Arc<AtomicBool>>) {
        self.machine.set_invocation_cancel(cancel);
    }

    /// Select the logical invocation's cumulative CPU owner. No descriptor,
    /// native stack or active thread-clock segment is retained between calls.
    pub fn set_invocation_cpu_budget(
        &mut self,
        budget: Option<Arc<crate::execution_cpu::ExecutionCpuBudget>>,
    ) {
        self.machine.set_invocation_cpu_budget(budget);
    }

    /// Check invocation and resource cancellation before consuming a parked
    /// continuation or constructing a resume answer.
    pub fn cancellation_requested(&mut self, realm: RealmId) -> bool {
        self.machine.invocation_cancel_requested() || self.realm_cancel_handle(realm).is_cancelled()
    }

    /// Obtain a clone-able cancellation handle scoped to ONE runtime
    /// resource scope, lazily minting that scope's flag on first request.
    /// Cancelling this handle aborts only runs/calls made with `realm` --
    /// a sibling resource scope's run on the same machine is unaffected, because
    /// [`Self::run_entry`]/[`Self::run_entry_retained`] install the ACTIVE
    /// call's flag (via [`ResourceLedger::cancel_flag`]) into the shared
    /// `MachineState`, not a machine-wide flag.
    ///
    /// A cancelled resource scope's flag is NOT auto-cleared after the cancelled run
    /// completes -- same discipline as `PreparedMachine`'s own
    /// [`CancelHandle`] (whose own doc says "call `reset` between runs if
    /// you intend to reuse"): the caller decides when a resource scope is done
    /// retrying and calls [`CancelHandle::reset`] explicitly.
    pub fn realm_cancel_handle(&mut self, realm: RealmId) -> CancelHandle {
        CancelHandle::from_flag(self.handles.cancel_flag(realm))
    }

    /// SCOPE EXIT: close resource scope `realm`, releasing every parked frame and value
    /// handle it owns. Mirrors `PreparedMachine::close_realm`'s contract:
    ///
    /// - every frame parked under `realm` ([`Self::park`]) is removed and
    ///   its continuation's stowed root deregistered;
    /// - every [`PreparedHandle`] minted under `realm` (by
    ///   [`Self::inspect_outer`] or a call's retained results) has its
    ///   persistent-root registration removed before its cell is freed; the
    ///   heap value becomes collectable once nothing else reaches it;
    /// - the resource scope's cancel flag entry is dropped;
    /// - sibling resource scopes and their frames/handles are untouched;
    /// - `RealmId::ROOT`-tagged handles ([`Self::retain_top`]'s session-level
    ///   bindings) are never affected by any `close_realm` call -- they are
    ///   not part of any resource scope a caller can close this way.
    ///
    /// Returns `(frames_dropped, handles_released)`. Closing a resource scope that
    /// owns nothing is a no-op `(0, 0)` -- idempotent by construction, so a
    /// retirement path that can race a wholesale teardown stays safe.
    pub fn close_realm(&mut self, realm: RealmId) -> (usize, usize) {
        if realm == RealmId::ROOT {
            return (0, 0);
        }
        let closed = self.handles.close_realm(realm);
        let frames_dropped = closed.frames.len();
        let handles_released = closed.handles.len();
        drop(closed.frames);
        drop(closed.handles);
        self.assert_rooting_receipt();
        (frames_dropped, handles_released)
    }

    /// The rooting receipt: every parked continuation is a registered stowed
    /// root for its whole parked lifetime, so the two counts agree at every
    /// quiescent point. `debug_assert` as on the Core machine: a violation is
    /// a soundness bug worth a debug crash, not a release-mode cost.
    fn assert_rooting_receipt(&self) {
        debug_assert_eq!(
            self.machine.stowed_roots_count(),
            self.handles.counts().parked_continuations,
            "rooting receipt violated: stowed_roots_count() must equal the parked \
             continuation count at every quiescent point"
        );
    }

    // --- parked continuations ---------------------------------------------

    /// Park a retained continuation under `realm`. The handle leaves the
    /// handle ledger and its root slot moves from the persistent-root list to
    /// the stowed-root list: the frame now owns the value's liveness, and
    /// only [`Self::take_parked`] or [`Self::close_realm`] ends it. The
    /// handle must be live under `realm`; a foreign, released or other-scope
    /// handle is [`ExecutionError::UnknownPreparedHandle`]. This call consumes
    /// the supplied continuation handle on every outcome. The minted
    /// [`ContinuationId`] is the only token that names a successful frame
    /// afterwards; no [`PreparedHandle`] ever is.
    ///
    /// `live_payload` is an already-tenured retained value. Its original
    /// handle remains in the ledger until this call transfers its slot and
    /// exact representation into the frame. This call consumes a local
    /// payload handle on every outcome, settling it on refusal.
    pub fn park(
        &mut self,
        continuation: PreparedHandle,
        realm: RealmId,
        live_payload: Option<PreparedHandle>,
        request: ParkRequest,
    ) -> Result<ContinuationId, ExecutionError> {
        let ParkRequest { evidence, .. } = request;
        if let Err(error) = self.ensure_handle_access() {
            self.release(continuation);
            if let Some(payload) = live_payload {
                self.release(payload);
            }
            return Err(error);
        }
        if live_payload.is_some_and(|payload| payload.raw == continuation.raw) {
            self.release(continuation);
            return Err(ExecutionError::UnknownPreparedHandle);
        }
        if self.handles.try_reserve_continuations(1).is_err() {
            self.release(continuation);
            if let Some(payload) = live_payload {
                self.release(payload);
            }
            return Err(runtime_error(&self.machine, RuntimeError::HeapOverflow));
        }
        // The payload stays in the handle ledger until this atomic transfer.
        // No generated call or collection can run before the frame owns it.
        let live_payload_root = match live_payload {
            Some(payload) => {
                let Some(root) = self.handles.take_managed_root(payload.raw, payload.rep) else {
                    self.release(continuation);
                    self.release(payload);
                    return Err(ExecutionError::UnknownPreparedHandle);
                };
                Some(root)
            }
            None => None,
        };
        let owned_here = self
            .handles
            .handle(continuation.raw)
            .is_some_and(|entry| entry.realm == realm);
        if !owned_here {
            self.release(continuation);
            return Err(ExecutionError::UnknownPreparedHandle);
        }
        let Some(entry) = self.handles.take_handle(continuation.raw) else {
            self.release(continuation);
            return Err(ExecutionError::UnknownPreparedHandle);
        };
        let mut sites = entry.sites;
        sites.merge(
            &SiteDependency::from_reply(evidence.reply)
                .into_iter()
                .collect(),
        );
        let mut slot = entry.slot;
        slot.stow()
            .map_err(|cause| runtime_error(&self.machine, cause))?;
        let id = self.handles.park(ContinuationFrame {
            cell: slot,
            realm,
            live_payload_root,
            evidence,
            sites,
        });
        self.assert_rooting_receipt();
        Ok(id)
    }

    /// Peek at a parked frame without consuming it: its resource scope and the
    /// evidence a resume validates against. `None` for an unknown id.
    #[must_use]
    pub fn parked(&self, id: ContinuationId) -> Option<(RealmId, &PreparedFrameEvidence)> {
        let frame = self.handles.continuation(id)?;
        Some((frame.realm, &frame.evidence))
    }

    /// The runtime resource scope owning the frame parked under `id`, if any.
    #[must_use]
    pub fn parked_realm(&self, id: ContinuationId) -> Option<RealmId> {
        self.handles.continuation(id).map(|frame| frame.realm)
    }

    /// The ids currently parked, ascending.
    #[must_use]
    pub fn parked_ids(&self) -> Vec<ContinuationId> {
        self.handles.parked_ids()
    }

    /// Number of frames currently parked on this machine.
    #[must_use]
    pub fn parked_count(&self) -> usize {
        self.handles.counts().parked_continuations
    }

    /// Number of stowed roots registered on this machine: the rooting
    /// receipt's other half, equal to [`Self::parked_count`] at quiescence.
    #[must_use]
    pub fn stowed_roots_count(&self) -> usize {
        self.machine.stowed_roots_count()
    }

    /// Consume the frame parked under `id`: its continuation returns to the
    /// handle registry under the frame's resource scope (the root slot moves back to the
    /// persistent-root list) so it can be passed to the runner's resume entry
    /// as a `Managed` argument, alongside the frame's evidence. Every failure
    /// leaves the frame parked and rooted. The frame's resource-scope cancel flag is
    /// the same flag the resumed call installs, since both come from this
    /// ledger.
    pub fn take_parked(
        &mut self,
        id: ContinuationId,
    ) -> Result<(PreparedHandle, PreparedFrameEvidence), ExecutionError> {
        self.ensure_handle_access()?;
        let result = take_parked_on(&self.machine, &mut self.handles, id);
        self.assert_rooting_receipt();
        result
    }

    /// Admit this thread and the runner's frame budget before consuming the
    /// parked frame. Admission refusal leaves the original frame rooted.
    pub fn run_parked_entry_retained(
        &mut self,
        id: ContinuationId,
        answer: PreparedHandle,
        options: PreparedCallOptions,
    ) -> Result<(RealmId, PreparedFrameEvidence, PreparedResultBatch), ExecutionError> {
        self.ensure_handle_access()?;
        let frame = self
            .handles
            .continuation(id)
            .ok_or(ExecutionError::UnknownContinuation(id))?;
        let (realm, evidence) = (frame.realm, frame.evidence);
        let program = self.programs.attached(evidence.runner)?;
        let statics = self
            .static_catalog
            .as_ref()
            .ok_or(ExecutionError::Invariant("resume: no static catalog"))?
            .borrow();
        let native_stack =
            NativeStackScope::borrowed(&self.machine).map_err(runtime_error_without_machine)?;
        let admission = native_stack
            .admit_entry(program.program.get().pipeline.native_frame_maximum())
            .map_err(runtime_error_without_machine)?;
        let cancel = self.handles.cancel_flag(realm);
        // Settle reusable admission failures too, after accounting guards drop.
        let result = (|| {
            // Accounting admission precedes the affine frame transfer, just like
            // native-stack admission. A spent budget leaves the parked owner intact.
            let cpu = self
                .machine
                .enter_cpu_segment()
                .map_err(|cause| runtime_error(&self.machine, cause))?;
            let (continuation, _) = take_parked_on(&self.machine, &mut self.handles, id)?;
            let result = program.run_entry_retained(
                admission,
                evidence.resume_entry,
                &[
                    PreparedInput::Managed(continuation),
                    PreparedInput::Managed(answer),
                ],
                options,
                cancel,
                realm,
                &self.machine,
                &mut self.vmctx,
                &mut self.old_space,
                &self.descriptors,
                &mut self.handles,
                &statics,
                &self.descriptor_registry,
            );
            drop(self.handles.take_handle(continuation.raw));
            finish_retained_cpu_call(&self.machine, cpu, &mut self.handles, result)
        })();
        self.machine.end_prepared_call();
        result.map(|batch| (realm, evidence, batch))
    }

    /// Transfer the frame's live payload cell into a retained handle. The
    /// frame keeps its continuation; the payload retains its exact word and
    /// representation under the same persistent registration. Destination
    /// capacity is admitted before custody moves. `None` means the frame or
    /// its untaken payload is absent.
    pub fn take_live_payload_handle(
        &mut self,
        id: ContinuationId,
    ) -> Result<Option<ValueHandle>, ExecutionError> {
        self.take_live_payload_handle_owned_by(id, None)
    }

    /// Transfer a payload into `owner`, or the frame's realm when omitted.
    /// This allows a completion value to outlive the frame's resource scope.
    pub fn take_live_payload_handle_owned_by(
        &mut self,
        id: ContinuationId,
        owner: Option<RealmId>,
    ) -> Result<Option<ValueHandle>, ExecutionError> {
        self.ensure_handle_access()?;
        if self
            .handles
            .continuation(id)
            .is_none_or(|frame| frame.live_payload_root.is_none())
        {
            return Ok(None);
        }
        self.handles
            .try_reserve_handles(1)
            .map_err(|_| runtime_error(&self.machine, RuntimeError::HeapOverflow))?;
        let frame = self
            .handles
            .continuation_mut(id)
            .expect("the frame remains owned during capacity admission");
        let realm = owner.unwrap_or(frame.realm);
        let mut root = frame
            .live_payload_root
            .take()
            .expect("the checked payload remains owned until transfer");
        root.sites.merge(
            &SiteDependency::from_reply(frame.evidence.reply)
                .into_iter()
                .collect(),
        );
        let (slot, rep, sites) = root.into_parts();
        let handle = self
            .handles
            .insert_handle_with_sites(slot, realm, rep, sites);
        self.assert_rooting_receipt();
        Ok(Some(handle))
    }

    pub(super) fn ensure_handle_access(&self) -> Result<(), ExecutionError> {
        if self.machine.disposition() == MachineDisposition::Unavailable {
            return Err(ExecutionError::Runtime(
                self.machine.last_failure().unwrap_or(MachineFailure {
                    cause: crate::host_fns::bad_pointer(),
                    disposition: MachineDisposition::Unavailable,
                }),
            ));
        }
        Ok(())
    }

    /// [`Self::inspect_outer`] over a bare [`ValueHandle`] this machine
    /// already minted (a [`crate::suspension::RootCustody`]'s, for one),
    /// rather than a [`PreparedHandle`] a caller obtained from an earlier
    /// inspection or run result. `rep` and the owning `realm` are recovered
    /// from the handle ledger itself -- never assumed -- since a mint can be
    /// `UnliftedRef` as well as the ordinary lifted case.
    pub fn inspect_retained(
        &mut self,
        handle: ValueHandle,
    ) -> Result<PreparedOuter, ExecutionError> {
        let entry = self
            .handles
            .handle(handle)
            .ok_or(ExecutionError::UnknownPreparedHandle)?;
        let rep = entry.rep;
        let realm = entry.realm;
        self.inspect_outer(PreparedHandle { raw: handle, rep }, realm)
    }

    /// Inspect one constructor layer of a retained value without forcing it.
    ///
    /// Every managed field receives its own persistent root before the
    /// descriptor reader releases the active nursery borrow. The source
    /// handle remains owned by this machine and can be inspected again.
    pub fn inspect_outer(
        &mut self,
        handle: PreparedHandle,
        realm: RealmId,
    ) -> Result<PreparedOuter, ExecutionError> {
        self.ensure_handle_access()?;
        let entry = self
            .handles
            .handle(handle.raw)
            .filter(|entry| entry.realm == realm)
            .ok_or(ExecutionError::UnknownPreparedHandle)?;
        let sites = entry.sites.clone();
        let source = Some(entry.slot.physical()).ok_or(ExecutionError::UnknownPreparedHandle)?;
        let word = unsafe { source.current() } as usize;
        if word == 0 {
            return Err(ExecutionError::UnknownPreparedHandle);
        }
        // The object this handle roots may belong to ANY installed program --
        // that is the whole point of a shared heap -- so inspection always
        // reads through the machine-wide descriptor registry/static union,
        // never one program's own metadata.
        let (identity, fields) = self.inspect_constructor(super::observe::ObservationSeed {
            word,
            rep: handle.rep,
        })?;
        let words = RootWords::new(fields.len())?;
        let mut managed = Vec::new();
        let mut output = Vec::new();
        managed
            .try_reserve_exact(fields.len())
            .map_err(|_| runtime_error(&self.machine, RuntimeError::HeapOverflow))?;
        output
            .try_reserve_exact(fields.len())
            .map_err(|_| runtime_error(&self.machine, RuntimeError::HeapOverflow))?;
        for (field_index, field) in fields.iter().copied().enumerate() {
            words.write(field_index, field.word as u64)?;
            match field.rep {
                RuntimeRep::LiftedRef | RuntimeRep::UnliftedRef => {
                    managed.push((field_index, field.rep));
                    output.push(PreparedResult::Void);
                }
                RuntimeRep::Void => {
                    return Err(ExecutionError::Observation(
                        super::ObservationFailure::Integrity(
                            tidepool_heap::execution_descriptor::DescriptorTraceError::InvalidRange,
                        ),
                    ));
                }
                RuntimeRep::Address => {
                    return Err(
                        super::ObservationFailure::Representation(RuntimeRep::Address).into(),
                    );
                }
                RuntimeRep::Int(_) | RuntimeRep::Word(_) | RuntimeRep::Float(_) => {
                    output.push(PreparedResult::Scalar(field.word as u64));
                }
            }
        }
        self.handles
            .try_reserve_handles(managed.len())
            .map_err(|_| runtime_error(&self.machine, RuntimeError::HeapOverflow))?;
        let mut selected = Vec::new();
        selected
            .try_reserve_exact(managed.len())
            .map_err(|_| runtime_error(&self.machine, RuntimeError::HeapOverflow))?;
        for &(field_index, _) in &managed {
            selected.push(unsafe { words.as_mut_ptr().add(field_index).cast::<*mut u8>() });
        }
        let mark = self.machine.rust_roots_mark();
        for &(field_index, _) in &managed {
            let slot = unsafe { words.as_mut_ptr().add(field_index).cast::<*mut u8>() };
            self.machine.register_rust_root(slot);
        }
        let _roots = TemporaryRoots {
            machine: &self.machine,
            mark,
        };
        if !managed.is_empty() {
            if unsafe { self.machine.prepared_old_space() }.is_some() {
                return Err(runtime_error(&self.machine, crate::host_fns::bad_pointer()));
            }
            unsafe { self.machine.install_prepared_old_space(&self.old_space) };
            let retained = unsafe {
                self.old_space.retain_prepared(
                    &self.machine,
                    &mut self.vmctx,
                    &selected,
                    &self.descriptors,
                )
            };
            self.machine.clear_prepared_old_space();
            let roots = retained.map_err(|cause| runtime_error(&self.machine, cause))?;
            if roots.len() != managed.len() {
                drop(roots);
                return Err(runtime_error(&self.machine, crate::host_fns::bad_pointer()));
            }
            for ((field_index, rep), root) in managed.into_iter().zip(roots) {
                let raw = self
                    .handles
                    .insert_handle_with_sites(root, realm, rep, sites.clone());
                output[field_index] = PreparedResult::Managed(PreparedHandle { raw, rep });
            }
        }
        Ok(PreparedOuter::Constructor {
            identity,
            fields: output,
        })
    }

    /// Read one constructor layer through the machine-wide descriptor/static
    /// union and the shared nursery/old-space -- the object may have been
    /// produced by any installed program.
    fn inspect_constructor(
        &self,
        seed: super::observe::ObservationSeed,
    ) -> Result<(DataConId, Vec<super::observe::ObservationSeed>), ExecutionError> {
        let heap = self.observation_heap()?;
        heap.inspect_constructor(seed).map_err(ExecutionError::from)
    }

    /// Build a non-forcing view over the machine-wide nursery/static/old-space
    /// union as it stands right now -- the shared construction behind
    /// [`Self::inspect_constructor`] and [`Self::install`]'s import
    /// re-verification. Requires a live heap (at least one program already
    /// installed); [`Self::install`] only reaches this after a declared
    /// import's handle has resolved, which itself requires a live heap.
    pub(super) fn observation_heap(
        &self,
    ) -> Result<super::observe::ObservationHeap<'_>, ExecutionError> {
        self.observation_heap_and_starts().map(|(heap, _, _)| heap)
    }

    /// [`Self::observation_heap`] over the descriptor space's one static
    /// catalog. Also returns the nursery base address and its exact-start
    /// bitmap (bit `i` is the word at `base + 8 * i`).
    fn observation_heap_and_starts(
        &self,
    ) -> Result<(super::observe::ObservationHeap<'_>, usize, Vec<u64>), ExecutionError> {
        let (start, size) = self
            .machine
            .gc_active_range()
            .ok_or_else(|| runtime_error(&self.machine, crate::host_fns::bad_pointer()))?;
        let cursor = (self.vmctx.alloc_ptr as usize)
            .checked_sub(start as usize)
            .filter(|cursor| *cursor <= size && *cursor % std::mem::size_of::<u64>() == 0)
            .ok_or_else(|| runtime_error(&self.machine, crate::host_fns::bad_pointer()))?;
        let nursery = unsafe {
            std::slice::from_raw_parts(start.cast::<u64>(), cursor / std::mem::size_of::<u64>())
        };
        let mut starts = Vec::new();
        let mut scanned_words = 0;
        super::observe::append_exact_starts(
            nursery,
            &self.descriptor_registry,
            &mut starts,
            &mut scanned_words,
        )?;
        let catalog = self
            .static_catalog
            .as_ref()
            .ok_or(ExecutionError::Invariant("observation: no static catalog"))?
            .borrow();
        let heap = super::observe::ObservationHeap::new_with_registry_and_starts(
            nursery,
            catalog,
            &self.descriptor_registry,
            &starts,
            Some(&*self.old_space),
            &self.machine,
        )
        .map_err(ExecutionError::from)?;
        Ok((heap, start as usize, starts))
    }

    #[cfg(test)]
    pub(crate) fn persistent_roots_count(&self, id: ProgramId) -> usize {
        let Some(program) = self.programs.retained.get(&id) else {
            return 0;
        };
        // A program-scoped count: the machine's registered persistent roots
        // that fall inside this program's own root block (its top words; the
        // import words follow them in the same block). Proves the actual
        // registration happened (not merely that metadata implies it should
        // have) -- see `two_closed_programs_share_one_machine_across_a_forced_collection`.
        let compiled = program.program.get();
        let block = program.roots.as_mut_ptr() as usize;
        let range_end = block + compiled.top_slots.len() * std::mem::size_of::<u64>();
        let mut roots = Vec::new();
        self.machine.extend_persistent_roots(&mut roots);
        roots
            .into_iter()
            .filter(|&slot| {
                let address = slot as usize;
                address >= block && address < range_end
            })
            .count()
    }

    /// Whether `identity`'s import slot on program `id` is itself a
    /// registered persistent root right now -- the direct root-accounting
    /// proof (`tidepool/codegen/CLAUDE.md` "Root accounting") that
    /// `install_program` actually registered it, distinct from and stronger
    /// than any GC-survival inference: an already-`retain_prepared`d value's
    /// OWN root slot is never relocated by a minor collection (old space is
    /// compacted only on an explicit major pass this machine never runs), so
    /// a skipped registration for the import slot specifically would not be
    /// exposed by the underlying object moving -- it is exposed here, and by
    /// the deregistration-count check callers can build from it.
    #[cfg(test)]
    pub(crate) fn import_slot_is_registered_root(
        &self,
        id: ProgramId,
        identity: &tidepool_repr::execution_schema::SymbolIdentity,
    ) -> bool {
        let Some(program) = self.programs.retained.get(&id) else {
            return false;
        };
        let compiled = program.program.get();
        let Some(address) = compiled
            .import_slots
            .iter()
            .find(|candidate| &candidate.identity == identity)
            .and_then(|candidate| program.roots.slot_address(candidate.slot))
        else {
            return false;
        };
        let mut roots = Vec::new();
        self.machine.extend_persistent_roots(&mut roots);
        roots.into_iter().any(|root| root == address)
    }

    /// The program's top words (its block without the import words).
    #[cfg(test)]
    pub(crate) fn top_words(&self, id: ProgramId) -> Vec<u64> {
        let Some(program) = self.programs.retained.get(&id) else {
            return Vec::new();
        };
        let compiled = program.program.get();
        let mut snapshot = program.roots.snapshot();
        snapshot.truncate(compiled.top_slots.len());
        snapshot
    }

    /// The live heap pointer a retained handle's root slot currently holds
    /// (not the slot's own bookkeeping address). Two handles that read the
    /// SAME value here -- across a collection, and regardless of which
    /// installed program produced either handle -- point at the identical
    /// heap object: identity, not a copy. `None` for an unknown handle.
    #[cfg(test)]
    pub(crate) fn handle_current_pointer(&self, handle: PreparedHandle) -> Option<usize> {
        self.handles
            .handle(handle.raw)
            .map(|entry| unsafe { entry.slot.current() } as usize)
    }

    /// Retain one of an installed program's own top-level bindings as a
    /// handle, without running anything: the value a later program can
    /// import by identity. `value` must name a heap or static top of
    /// `program` (a raw byte top has no managed representation and is
    /// `Unsupported::HostArguments`-class refused as `MissingEntry`); the
    /// handle roots the top's current object through its own persistent
    /// slot, exactly as a retained entry result does, so the top table's
    /// own slot and this handle stay two roots to one object.
    pub fn retain_top(
        &mut self,
        id: ProgramId,
        value: ValueId,
    ) -> Result<PreparedHandle, ExecutionError> {
        self.ensure_handle_access()?;
        let installed = self.programs.attached(id)?;
        let sites = SiteDependencies::union_many(installed.sites.values());
        let compiled = installed.program.get();
        if compiled.byte_tops.contains_key(&value) {
            return Err(ExecutionError::MissingEntry(value));
        }
        let slot = *compiled
            .top_slots
            .get(&value)
            .ok_or(ExecutionError::MissingEntry(value))?;
        let word = installed
            .roots
            .read(slot)
            .map_err(|cause| runtime_error(&self.machine, cause))?;
        if word == 0 {
            return Err(ExecutionError::MissingEntry(value));
        }
        let words = RootWords::new(1)?;
        words.write(0, word)?;
        let source = words.as_mut_ptr().cast::<*mut u8>();
        let mark = self.machine.rust_roots_mark();
        self.machine.register_rust_root(source);
        let _roots = TemporaryRoots {
            machine: &self.machine,
            mark,
        };
        self.handles
            .try_reserve_handles(1)
            .map_err(|_| runtime_error(&self.machine, RuntimeError::HeapOverflow))?;
        if unsafe { self.machine.prepared_old_space() }.is_some() {
            return Err(runtime_error(&self.machine, crate::host_fns::bad_pointer()));
        }
        unsafe { self.machine.install_prepared_old_space(&self.old_space) };
        let retained = unsafe {
            self.old_space.retain_prepared(
                &self.machine,
                &mut self.vmctx,
                &[source],
                &self.descriptors,
            )
        };
        self.machine.clear_prepared_old_space();
        let mut roots = retained.map_err(|cause| runtime_error(&self.machine, cause))?;
        let Some(root) = roots.pop().filter(|_| roots.is_empty()) else {
            drop(roots);
            return Err(runtime_error(&self.machine, crate::host_fns::bad_pointer()));
        };
        let raw = self.handles.insert_handle_with_sites(
            root,
            RealmId::ROOT,
            RuntimeRep::LiftedRef,
            sites,
        );
        Ok(PreparedHandle {
            raw,
            rep: RuntimeRep::LiftedRef,
        })
    }

    /// Create independent custody of the live handle's current object without
    /// forcing or copying it. The source root remains owned by its ledger entry.
    pub fn retain_handle_value(
        &mut self,
        handle: PreparedHandle,
        owner: RealmId,
    ) -> Result<PreparedHandle, ExecutionError> {
        self.ensure_handle_access()?;
        let entry = self
            .handles
            .handle(handle.raw)
            .filter(|entry| entry.rep == handle.rep)
            .ok_or(ExecutionError::UnknownPreparedHandle)?;
        let sites = entry.sites.clone();
        let pointer = unsafe { entry.slot.current() };
        if pointer.is_null() {
            return Err(ExecutionError::UnknownPreparedHandle);
        }
        self.handles
            .try_reserve_handles(1)
            .map_err(|_| runtime_error(&self.machine, RuntimeError::HeapOverflow))?;
        // A live handle already roots an admitted managed object. Registering
        // another root neither enters generated code nor triggers collection.
        let root = crate::old_space::OwnedRootCell::new(&self.machine, pointer)
            .map_err(|cause| runtime_error(&self.machine, cause))?;
        Ok(PreparedHandle {
            raw: self
                .handles
                .insert_handle_with_sites(root, owner, handle.rep, sites),
            rep: handle.rep,
        })
    }

    /// Run an incremental construction in a fresh, invariant scope. Nodes
    /// cannot escape or cross scopes. Dropping the builder publishes no handle
    /// and releases all temporary roots; `finish` publishes an owned handle.
    pub fn managed_builder<'machine, R, E>(
        &'machine mut self,
        build: impl for<'build> FnOnce(ManagedBuilder<'build, 'machine, 'code>) -> Result<R, E>,
    ) -> Result<R, E>
    where
        E: From<ExecutionError>,
    {
        build(ManagedBuilder::new(self)?)
    }

    /// Borrow the stable collector-updated cell for a live exact handle.
    /// Its readable lifetime prevents mutable release, transfer or collection.
    #[must_use]
    pub fn handle_root(&self, handle: PreparedHandle) -> Option<crate::old_space::RootRef<'_>> {
        self.handles
            .handle(handle.raw)
            .filter(|entry| entry.rep == handle.rep)
            .map(|entry| entry.slot.borrowed())
    }

    /// Borrow a live cell by its process-unique identity. Unknown or released
    /// identities have no cell, even if an allocator reuses an old address.
    #[must_use]
    pub fn handle_slot(&self, handle: ValueHandle) -> Option<crate::old_space::RootRef<'_>> {
        self.handles
            .handle(handle)
            .map(|entry| entry.slot.borrowed())
    }

    /// Move a retained handle into the machine's own ROOT scope, so closing
    /// the resource scope it was minted under no longer releases it. The session value
    /// session calls this when it binds a run's result: from then on the
    /// binding owns the value's lifetime and ends it through [`Self::release`].
    /// `false` for an unknown or already released handle.
    pub fn adopt_handle(&mut self, handle: PreparedHandle) -> bool {
        self.handles.rehome_handle(handle.raw, RealmId::ROOT)
    }

    /// Every persistent root this machine has registered, whatever program
    /// owns it -- the ledger a session's scope-retirement receipt is checked
    /// against, as `PreparedMachine::persistent_roots_count` is for Core.
    #[must_use]
    pub fn total_persistent_roots(&self) -> usize {
        self.machine.persistent_roots_count()
    }

    /// Materialize a retained value as a bridge `HaskellValue`, forcing its lazy
    /// fields through program `id`'s force adapter under the value's own
    /// resource-scope cancel flag and the owning invocation flag. The handle stays
    /// retained: forcing may evaluate and
    /// move the graph it roots, and the handle's root slot follows the move.
    /// `budget` bounds observed nodes and copied payload bytes together, and
    /// exhausting it fails the whole observation.
    pub fn observe_handle(
        &mut self,
        id: ProgramId,
        handle: PreparedHandle,
        budget: usize,
    ) -> Result<HaskellValue, ExecutionError> {
        self.observe_handle_with(
            id,
            handle,
            budget,
            crate::observation::BudgetPolicy::Complete,
        )
    }

    /// [`Self::observe_handle`], but an exhausted budget CUTS instead of
    /// failing: the walk stops where the budget ran out and
    /// [`crate::observation::oversize_cut`] stands in for each subtree it did
    /// not read. What comes back is a SELECTION of the value, never the whole
    /// of it, and [`crate::observation::contains_oversize_sentinel`] is how a
    /// caller tells the two apart. Every other observation failure — an
    /// unauthenticated address, a descriptor integrity error, an unobservable
    /// object kind — still fails, because each of those says something is
    /// actually wrong rather than merely large. The handle stays retained
    /// either way, so the value the cut omitted remains reachable.
    pub fn observe_handle_bounded(
        &mut self,
        id: ProgramId,
        handle: PreparedHandle,
        budget: usize,
    ) -> Result<HaskellValue, ExecutionError> {
        self.observe_handle_with(
            id,
            handle,
            budget,
            crate::observation::BudgetPolicy::Bounded,
        )
    }

    fn observe_handle_with(
        &mut self,
        id: ProgramId,
        handle: PreparedHandle,
        budget: usize,
        policy: crate::observation::BudgetPolicy,
    ) -> Result<HaskellValue, ExecutionError> {
        self.ensure_handle_access()?;
        let (word, realm) = self
            .handles
            .handle(handle.raw)
            .map(|entry| (unsafe { entry.slot.current() } as usize, entry.realm))
            .filter(|(word, _)| *word != 0)
            .ok_or(ExecutionError::UnknownPreparedHandle)?;
        let cancel = self.handles.cancel_flag(realm);
        let program = self.programs.attached(id)?.program.get();
        let native_stack =
            NativeStackScope::borrowed(&self.machine).map_err(runtime_error_without_machine)?;
        let admission = native_stack
            .admit_entry(program.pipeline.native_frame_maximum())
            .map_err(runtime_error_without_machine)?;
        self.vmctx.prepared_stack_limit = admission.limit();
        self.machine
            .begin_prepared_call()
            .map_err(ExecutionError::Runtime)?;
        self.machine.set_cancel_flag(cancel);
        let static_catalog = self
            .static_catalog
            .as_ref()
            .ok_or(ExecutionError::Invariant("observe: no static catalog"))?
            .borrow();
        let observed = {
            let _cancel = CancelScope(&self.machine);
            let _scope = OldSpaceScope::new(&self.machine, &self.old_space)?;
            super::forcing::observe_results(
                &self.machine,
                program,
                &mut self.vmctx,
                &static_catalog,
                &self.descriptor_registry,
                &self.old_space,
                &[super::observe::ObservationSeed {
                    word,
                    rep: handle.rep,
                }],
                budget,
                policy,
            )
        };
        self.machine.end_prepared_call();
        let mut values = match observed {
            Ok(values) => values,
            Err(ExecutionError::Observation(error @ super::ObservationFailure::Integrity(_))) => {
                self.machine.set_first_cause(crate::host_fns::bad_pointer());
                return Err(runtime_error_from_machine_or_observation(
                    &self.machine,
                    error,
                ));
            }
            Err(error) => return Err(error),
        };
        values
            .pop()
            .ok_or_else(|| runtime_error(&self.machine, crate::host_fns::bad_pointer()))
    }

    /// The runtime resource scope `handle` is currently live under, or
    /// `None` for an unknown, foreign or released handle. Answered from the
    /// machine's own `ResourceLedger`, the single owner of that fact.
    #[must_use]
    pub fn handle_realm(&self, handle: PreparedHandle) -> Option<RealmId> {
        self.handles.handle(handle.raw).map(|entry| entry.realm)
    }

    /// Look up a bare `ValueHandle` (as a `Handle`/`FramedHandle` resume
    /// delivers it) as this machine's own [`PreparedHandle`], when it is
    /// live in this machine's ledger. Every handle this engine mints roots a
    /// lifted reference, so `rep` is always `RuntimeRep::LiftedRef` — the
    /// only check possible on this route, matching Core's own lack of a
    /// deeper type check for a bare handle delivery. No resource-scope check: a
    /// handle is meant to move between parked continuations across resource
    /// scopes.
    #[must_use]
    pub fn prepared_handle_of(&self, raw: ValueHandle) -> Option<PreparedHandle> {
        let entry = self.handles.handle(raw)?;
        Some(PreparedHandle {
            raw,
            rep: entry.rep,
        })
    }

    /// The program whose descriptor owns the object `handle` currently
    /// refers to (following any settled thunk indirection), for a rooted
    /// apply's hosting-program choice
    /// (`tidepool-runtime::session::prepared::PreparedEngine::hosting_program`).
    /// `None` for an unknown/released handle, a null slot, a reference into a
    /// static region whose owner is not in [`Self::region_owners`] (should
    /// not happen: every installed program's own region is pushed there), or
    /// any representation this machine cannot trace. Mirrors
    /// [`Self::mark_live_programs`]'s single mark step, but for one handle
    /// rather than a whole-heap worklist.
    #[must_use]
    pub fn owner_of_handle(&self, handle: PreparedHandle) -> Option<ProgramId> {
        let word = self
            .handles
            .handle(handle.raw)
            .map(|entry| unsafe { entry.slot.current() } as usize)?;
        if word == 0 {
            return None;
        }
        let (heap, _, _) = self.observation_heap_and_starts().ok()?;
        match heap.trace_step(word, |_| {}).ok()? {
            super::observe::Traced::Object { header } => self.header_owners.get(&header).copied(),
            super::observe::Traced::Static { region_start } => {
                self.region_owners.get(&region_start).copied()
            }
        }
    }

    /// Test-only: fail the `occurrence`th poll of `point` in the next call(s)
    /// with `cause`, through the same status path as real cancellation. The
    /// injection is consumed when it fires; an unfired one stays armed.
    #[cfg(test)]
    pub(super) fn fail_prepared_at(
        &self,
        point: crate::prepared_control::PreparedSafepoint,
        occurrence: usize,
        cause: crate::host_fns::RuntimeError,
    ) {
        self.machine.fail_prepared_at(point, occurrence, cause);
    }

    /// Whether a retained handle's value is already in weak head normal form
    /// (a constructor, function or PAP, following any settled thunk
    /// indirection), read without forcing -- the fact an importing program's
    /// `required_evaluated` declaration is checked against.
    pub fn handle_is_evaluated(&self, handle: PreparedHandle) -> Result<bool, ExecutionError> {
        let word = self
            .handles
            .handle(handle.raw)
            .map(|entry| unsafe { entry.slot.current() } as usize)
            .filter(|word| *word != 0)
            .ok_or(ExecutionError::UnknownPreparedHandle)?;
        let heap = self.observation_heap()?;
        heap.resolves_to_whnf_value(word)
            .map_err(ExecutionError::from)
    }

    /// Execute with representation-checked values and retain every managed
    /// result before its temporary adapter storage can disappear. A managed
    /// argument may be a handle produced by ANY installed program on this
    /// machine -- they share one heap, so there is no "wrong owner" to
    /// reject (see the module doc); a handle from a different
    /// `PreparedMachine` is still rejected, by ledger emptiness.
    pub fn run_entry_retained(
        &mut self,
        id: ProgramId,
        entry: ValueId,
        arguments: &[PreparedInput],
        options: PreparedCallOptions,
        realm: RealmId,
    ) -> Result<PreparedResultBatch, ExecutionError> {
        let cancel = self.handles.cancel_flag(realm);
        let static_catalog = self
            .static_catalog
            .as_ref()
            .ok_or(ExecutionError::Invariant("run: no static catalog"))?
            .borrow();
        let program = self.programs.attached(id)?;
        let native_stack =
            NativeStackScope::borrowed(&self.machine).map_err(runtime_error_without_machine)?;
        let admission = native_stack
            .admit_entry(program.program.get().pipeline.native_frame_maximum())
            .map_err(runtime_error_without_machine)?;
        let result = program.run_entry_retained(
            admission,
            entry,
            arguments,
            options,
            cancel,
            realm,
            &self.machine,
            &mut self.vmctx,
            &mut self.old_space,
            &self.descriptors,
            &mut self.handles,
            &static_catalog,
            &self.descriptor_registry,
        );
        // The call's outcome is in `result`; nothing of it outlives the call.
        self.machine.end_prepared_call();
        result
    }

    /// Execute one scalar-only entry on the retained machine.
    pub fn run_entry(
        &mut self,
        id: ProgramId,
        entry: ValueId,
        arguments: &[u64],
        options: PreparedCallOptions,
        realm: RealmId,
    ) -> Result<RunResult, ExecutionError> {
        let cancel = self.handles.cancel_flag(realm);
        self.run_entry_with_raw_cancel(id, entry, arguments, options, cancel)
    }

    /// [`Self::run_entry`]'s primitive, taking an externally-owned cancel
    /// flag directly instead of minting one from a resource scope. `pub` (not
    /// crate-internal): both [`CompiledProgram::run_entry`] (`run.rs`)'s
    /// one-shot ephemeral-machine convenience API and callers in other
    /// crates that construct and control their own `Arc<AtomicBool>`
    /// directly (e.g. from a watchdog thread, or to pre-cancel a call before
    /// any resource scope/machine exists) use this instead of a resource scope -- that
    /// contract predates resource-scope cancellation and is out of C1's scope
    /// to migrate (dozens of existing test call sites).
    pub fn run_entry_with_raw_cancel(
        &mut self,
        id: ProgramId,
        entry: ValueId,
        arguments: &[u64],
        options: PreparedCallOptions,
        cancel: Arc<AtomicBool>,
    ) -> Result<RunResult, ExecutionError> {
        let static_catalog = self
            .static_catalog
            .as_ref()
            .ok_or(ExecutionError::Invariant("run: no static catalog"))?
            .borrow();
        let program = self.programs.attached(id)?;
        let native_stack =
            NativeStackScope::borrowed(&self.machine).map_err(runtime_error_without_machine)?;
        let admission = native_stack
            .admit_entry(program.program.get().pipeline.native_frame_maximum())
            .map_err(runtime_error_without_machine)?;
        let result = program.run_entry(
            admission,
            entry,
            arguments,
            options,
            cancel,
            &self.machine,
            &mut self.vmctx,
            &self.old_space,
            &static_catalog,
            &self.descriptor_registry,
        );
        self.machine.end_prepared_call();
        result
    }
}

/// A result Vec is not a root owner: explicit refusal retires its ledger
/// handles before any result can cross the native invocation boundary.
fn finish_retained_cpu_call(
    machine: &MachineState,
    cpu: crate::machine_state::MachineCpuScope<'_>,
    handles: &mut ResourceLedger,
    result: Result<PreparedResultBatch, ExecutionError>,
) -> Result<PreparedResultBatch, ExecutionError> {
    let accounting = cpu.finish();
    match (result, accounting) {
        (Ok(batch), Err(cause)) => {
            for value in batch.values {
                if let PreparedResult::Managed(handle) = value {
                    drop(handles.take_handle(handle.raw));
                }
            }
            Err(runtime_error(machine, cause))
        }
        (result, _) => result,
    }
}

fn take_parked_on(
    machine: &MachineState,
    handles: &mut ResourceLedger,
    id: ContinuationId,
) -> Result<(PreparedHandle, PreparedFrameEvidence), ExecutionError> {
    if handles.continuation(id).is_none() {
        return Err(ExecutionError::UnknownContinuation(id));
    }
    handles
        .try_reserve_handles(1)
        .map_err(|_| runtime_error(machine, RuntimeError::HeapOverflow))?;
    handles
        .continuation_mut(id)
        .expect("the frame remains owned until transfer")
        .cell
        .make_persistent()
        .map_err(|cause| runtime_error(machine, cause))?;
    let mut frame = handles
        .take_continuation(id)
        .expect("the transitioned frame is consumed without another boundary");
    let (evidence, realm) = (frame.evidence, frame.realm);
    drop(frame.live_payload_root.take());
    let raw =
        handles.insert_handle_with_sites(frame.cell, realm, evidence.continuation_rep, frame.sites);
    Ok((
        PreparedHandle {
            raw,
            rep: evidence.continuation_rep,
        },
        evidence,
    ))
}

fn collect_on(
    machine: &MachineState,
    vmctx: &mut VMContext,
    old_space: &OldSpace,
    reserve: usize,
) -> Result<(), ExecutionError> {
    // A machine remains reusable after its final program retires. Host-driven
    // collection has no generated frames, but the GC frame walker still needs
    // a registry to prove that fact. Keep one empty registry linked only for
    // this collection; never leave a pointer to a stack local in the ledger.
    struct EmptyRegistryScope<'a> {
        machine: &'a MachineState,
        linked: bool,
    }
    impl Drop for EmptyRegistryScope<'_> {
        fn drop(&mut self) {
            if self.linked {
                self.machine.clear_stack_map_registry();
            }
        }
    }
    let _native_stack =
        NativeStackScope::borrowed(machine).map_err(runtime_error_without_machine)?;
    let empty_registry = crate::stack_map::StackMapRegistry::new();
    let linked = machine.stack_map_chain().is_none();
    if linked {
        machine.set_stack_map_registry(&empty_registry);
    }
    let _registry_scope = EmptyRegistryScope { machine, linked };
    let _scope = OldSpaceScope::new(machine, old_space)?;
    let raw = unsafe { prepared_gc_trigger(vmctx, reserve) };
    let status = CallStatus::from_raw(i64::from(raw))
        .map_err(|_| runtime_error(machine, crate::host_fns::bad_pointer()))?;
    if status != CallStatus::Success || machine.prepared_call_status() != CallStatus::Success {
        return Err(runtime_error_for_status(machine, status));
    }
    Ok(())
}

struct ExactExport<'a> {
    image: &'a CompiledProgram,
    environment: &'a InstallationEnvironment,
    binding: ValueId,
}

/// Bind only an immutable function from the actual installed export. The
/// managed import slot remains a traced root, so its callable descriptor or
/// static region keeps that exact program and environment alive. No pointer
/// leaves the transaction or is shared with the image or a transferred parcel.
fn bind_exact_imports<'a>(
    image: &CompiledProgram,
    roots: &RootWords,
    mut selected: impl FnMut(usize, &super::plan::ImportSlot) -> Option<ExactExport<'a>>,
) -> Result<(), ExecutionError> {
    for (&global, &offset) in &image.dispatchers.exact_imports {
        let index = global.0 as usize;
        let slot = &image.import_slots[index];
        let Some(owner) = selected(index, slot) else {
            continue;
        };
        let export = &owner.image.top_exports[&owner.binding];
        if export.identity != slot.identity
            || export.entry_signature != slot.entry_signature
            || !export.evaluated
        {
            continue;
        }
        if let Some(entry) = export.exact_entry {
            let code = owner.image.pipeline.get_function_ptr(entry);
            roots.write(offset, code as u64)?;
            roots.write(offset + 1, std::ptr::from_ref(owner.environment) as u64)?;
        }
    }
    Ok(())
}

impl<'code> InstalledProgram<'code> {
    fn require_attachment(&self, id: ProgramId) -> Result<(), ExecutionError> {
        match self.attachment {
            RootAttachment::Detached => Err(ExecutionError::DetachedProgram(id)),
            RootAttachment::Attached | RootAttachment::Native(_) => Ok(()),
        }
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "retained entry execution independently borrows this program's own compiled entry alongside the machine-wide shared heap (machine, vmctx, old space, descriptor union) and the shared handle ledger"
    )]
    fn run_entry_retained(
        &self,
        admission: NativeEntryAdmission<'_>,
        entry: ValueId,
        arguments: &[PreparedInput],
        options: PreparedCallOptions,
        cancel: Arc<AtomicBool>,
        realm: RealmId,
        machine: &Rc<MachineState>,
        vmctx: &mut VMContext,
        old_space: &mut OldSpace,
        descriptors: &[Arc<ObjectDescriptor>],
        handles: &mut ResourceLedger,
        statics: &tidepool_heap::static_region::StaticRegionCatalog,
        descriptor_registry: &BTreeMap<usize, DescriptorMetadata>,
    ) -> Result<PreparedResultBatch, ExecutionError> {
        let (adapter, reps, result_contract, result_layout) = {
            let compiled = self
                .program
                .get()
                .entries
                .get(&entry)
                .ok_or(ExecutionError::MissingEntry(entry))?;
            (
                compiled.adapter,
                compiled.abi.physical_arguments().to_vec(),
                compiled.abi.semantic_results().clone(),
                compiled.abi.result_layout().clone(),
            )
        };
        if arguments.len() != reps.len() {
            return Err(ExecutionError::Arguments {
                expected: reps.len(),
                actual: arguments.len(),
            });
        }
        let mut sites = SiteDependencies::union_many(self.sites.values());
        for argument in arguments {
            if let PreparedInput::Managed(handle) = argument {
                if let Some(entry) = handles.handle(handle.raw) {
                    sites.merge(&entry.sites);
                }
            }
        }
        let argument_area = RootWords::new(arguments.len())?;
        let mut managed_arguments = Vec::new();
        for (argument_index, (argument, expected)) in arguments.iter().zip(&reps).enumerate() {
            let word = match (argument, expected) {
                (PreparedInput::Scalar(word), actual)
                    if !matches!(actual, RuntimeRep::LiftedRef | RuntimeRep::UnliftedRef) =>
                {
                    *word
                }
                (PreparedInput::Managed(handle), actual)
                    if *actual == handle.rep
                        && matches!(actual, RuntimeRep::LiftedRef | RuntimeRep::UnliftedRef) =>
                {
                    // Every installed program shares this machine's ledger:
                    // a handle produced by ANY of them is a legitimate
                    // argument here, so long as it is still live in this
                    // machine's ledger (see the module doc).
                    let entry = handles
                        .handle(handle.raw)
                        .ok_or(ExecutionError::UnknownPreparedHandle)?;
                    let word = unsafe { entry.slot.current() } as usize as u64;
                    if word == 0 {
                        return Err(ExecutionError::UnknownPreparedHandle);
                    }
                    managed_arguments.push(argument_index);
                    word
                }
                (PreparedInput::Managed(handle), actual) => {
                    return Err(ExecutionError::ArgumentRepresentation {
                        index: argument_index,
                        expected: *actual,
                        actual: handle.rep,
                    });
                }
                (PreparedInput::Scalar(_), actual) => {
                    return Err(ExecutionError::ArgumentRepresentation {
                        index: argument_index,
                        expected: *actual,
                        actual: RuntimeRep::Word(64),
                    });
                }
            };
            argument_area.write(argument_index, word)?;
        }
        let argument_mark = machine.rust_roots_mark();
        for argument_index in managed_arguments {
            let slot = unsafe {
                argument_area
                    .as_mut_ptr()
                    .add(argument_index)
                    .cast::<*mut u8>()
            };
            machine.register_rust_root(slot);
        }
        let _arguments = TemporaryRoots {
            machine,
            mark: argument_mark,
        };
        vmctx.prepared_stack_limit = admission.limit();
        machine
            .begin_prepared_call()
            .map_err(ExecutionError::Runtime)?;
        let cpu = machine
            .enter_cpu_segment()
            .map_err(|cause| runtime_error(machine, cause))?;
        machine.set_cancel_flag(cancel);
        let _cancel = CancelScope(machine);
        let result_words =
            (result_layout.payload_size() as usize).div_ceil(std::mem::size_of::<u64>());
        let results = try_root_words(result_words.max(1))?;
        let collections_before = machine.gc_generation();
        let pointer = self.program.get().pipeline.get_function_ptr(adapter);
        let raw = {
            let _intrinsic = super::ActiveIntrinsicScope::new(
                machine,
                self.program.get(),
                statics,
                descriptor_registry,
            )?;
            let _scope = OldSpaceScope::new(machine, old_space)?;
            #[cfg(test)]
            machine.native_entries.set(machine.native_entries.get() + 1);
            unsafe {
                let adapter: extern "C" fn(
                    *mut VMContext,
                    *const InstallationEnvironment,
                    *mut u64,
                    *const u64,
                ) -> i32 = std::mem::transmute(pointer);
                adapter(
                    vmctx,
                    &*self.environment,
                    results.as_mut_ptr(),
                    argument_area.as_mut_ptr(),
                )
            }
        };
        let status = CallStatus::from_raw(i64::from(raw))
            .map_err(|_| runtime_error(machine, crate::host_fns::bad_pointer()))?;
        if status != CallStatus::Success || machine.prepared_call_status() != CallStatus::Success {
            super::forcing::describe_raised_exception(
                machine,
                self.program.get(),
                vmctx,
                statics,
                descriptor_registry,
                old_space,
            );
            return Err(runtime_error_for_status(machine, status));
        }
        let result_reps = result_contract
            .returned_reps()
            .ok_or_else(|| runtime_error(machine, RuntimeError::NoSuccessReturned))?;
        let mark = machine.rust_roots_mark();
        register_result_roots(machine, &results, &result_layout);
        let _results = TemporaryRoots { machine, mark };
        if options.collect_before_observation {
            collect_on(machine, vmctx, old_space, 0)?;
        }
        let mut slots = Vec::new();
        let mut output = Vec::new();
        for (logical, rep) in result_reps.iter().copied().enumerate() {
            let Some(stored) = result_layout
                .logical_to_stored()
                .get(logical)
                .copied()
                .flatten()
            else {
                output.push(PreparedResult::Void);
                continue;
            };
            let field = &result_layout.fields()[stored as usize];
            let address = unsafe {
                results
                    .as_mut_ptr()
                    .cast::<u8>()
                    .add(field.offset() as usize)
            };
            if matches!(rep, RuntimeRep::LiftedRef | RuntimeRep::UnliftedRef) {
                slots.push(address.cast::<*mut u8>());
                output.push(PreparedResult::Void);
            } else {
                let mut bytes = [0_u8; 8];
                unsafe {
                    std::ptr::copy_nonoverlapping(
                        address,
                        bytes.as_mut_ptr(),
                        field.size() as usize,
                    )
                };
                output.push(PreparedResult::Scalar(u64::from_ne_bytes(bytes)));
            }
        }
        if !slots.is_empty() {
            // Reserve ledger ownership before retention publishes roots. An
            // allocation refusal must not leave roots with no releasing handle.
            handles
                .try_reserve_handles(slots.len())
                .map_err(|_| runtime_error(machine, RuntimeError::HeapOverflow))?;
            if unsafe { machine.prepared_old_space() }.is_some() {
                return Err(runtime_error(machine, crate::host_fns::bad_pointer()));
            }
            // Promotion mutates OldSpace, so its admission pointer is scoped
            // manually rather than held through an immutable Rust borrow.
            unsafe { machine.install_prepared_old_space(old_space) };
            let retained =
                unsafe { old_space.retain_prepared(machine, vmctx, &slots, descriptors) };
            machine.clear_prepared_old_space();
            let roots = retained.map_err(|cause| runtime_error(machine, cause))?;
            if roots.len() != slots.len() {
                drop(roots);
                return Err(runtime_error(machine, crate::host_fns::bad_pointer()));
            }
            let managed =
                result_reps.iter().copied().enumerate().filter(|(_, rep)| {
                    matches!(rep, RuntimeRep::LiftedRef | RuntimeRep::UnliftedRef)
                });
            for ((logical, rep), root) in managed.zip(roots) {
                let raw = handles.insert_handle_with_sites(root, realm, rep, sites.clone());
                output[logical] = PreparedResult::Managed(PreparedHandle { raw, rep });
            }
        }
        finish_retained_cpu_call(
            machine,
            cpu,
            handles,
            Ok(PreparedResultBatch {
                values: output,
                collections: machine.gc_generation().saturating_sub(collections_before),
            }),
        )
    }

    /// Execute one scalar-only entry on the shared machine.
    #[expect(
        clippy::too_many_arguments,
        reason = "entry execution independently borrows this program's own compiled entry alongside the machine-wide shared heap (machine, vmctx, old space, static/descriptor-registry unions)"
    )]
    fn run_entry(
        &self,
        admission: NativeEntryAdmission<'_>,
        entry: ValueId,
        arguments: &[u64],
        options: PreparedCallOptions,
        cancel: Arc<AtomicBool>,
        machine: &MachineState,
        vmctx: &mut VMContext,
        old_space: &OldSpace,
        statics: &tidepool_heap::static_region::StaticRegionCatalog,
        descriptor_registry: &BTreeMap<usize, DescriptorMetadata>,
    ) -> Result<RunResult, ExecutionError> {
        let (adapter, expected_arguments, has_managed_arguments, result_contract, result_layout) = {
            let compiled = self
                .program
                .get()
                .entries
                .get(&entry)
                .ok_or(ExecutionError::MissingEntry(entry))?;
            (
                compiled.adapter,
                compiled.abi.physical_arguments().len(),
                compiled
                    .abi
                    .semantic_arguments()
                    .iter()
                    .any(|rep| matches!(rep, RuntimeRep::LiftedRef | RuntimeRep::UnliftedRef)),
                compiled.abi.semantic_results().clone(),
                compiled.abi.result_layout().clone(),
            )
        };
        if has_managed_arguments {
            return Err(ExecutionError::Unsupported(Unsupported::HostArguments(
                entry,
            )));
        }
        if arguments.len() != expected_arguments {
            return Err(ExecutionError::Arguments {
                expected: expected_arguments,
                actual: arguments.len(),
            });
        }
        vmctx.prepared_stack_limit = admission.limit();
        machine
            .begin_prepared_call()
            .map_err(ExecutionError::Runtime)?;
        let cpu = machine
            .enter_cpu_segment()
            .map_err(|cause| runtime_error(machine, cause))?;
        machine.set_cancel_flag(cancel);
        let _cancel = CancelScope(machine);
        let mut argument_area = try_words(arguments.len())?;
        argument_area.copy_from_slice(arguments);
        let result_words =
            (result_layout.payload_size() as usize).div_ceil(std::mem::size_of::<u64>());
        let results = try_root_words(result_words.max(1))?;
        let collections_before = machine.gc_generation();
        let pointer = self.program.get().pipeline.get_function_ptr(adapter);
        let raw_status = {
            let _intrinsic = super::ActiveIntrinsicScope::new(
                machine,
                self.program.get(),
                statics,
                descriptor_registry,
            )?;
            let _scope = OldSpaceScope::new(machine, old_space)?;
            #[cfg(test)]
            machine.native_entries.set(machine.native_entries.get() + 1);
            unsafe {
                let adapter: extern "C" fn(
                    *mut VMContext,
                    *const InstallationEnvironment,
                    *mut u64,
                    *const u64,
                ) -> i32 = std::mem::transmute(pointer);
                adapter(
                    vmctx,
                    &*self.environment,
                    results.as_mut_ptr(),
                    argument_area.as_ptr(),
                )
            }
        };
        let status = match CallStatus::from_raw(i64::from(raw_status)) {
            Ok(status) => status,
            Err(_) => {
                machine.set_first_cause(crate::host_fns::bad_pointer());
                return Err(runtime_error_from_machine(machine));
            }
        };
        if status == CallStatus::IntegrityFailure {
            machine.set_first_cause(crate::host_fns::bad_pointer());
        }
        if status != CallStatus::Success || machine.prepared_call_status() != CallStatus::Success {
            super::forcing::describe_raised_exception(
                machine,
                self.program.get(),
                vmctx,
                statics,
                descriptor_registry,
                old_space,
            );
            return Err(runtime_error_for_status(machine, status));
        }
        if result_contract == ResultContract::NoSuccess {
            return Err(runtime_error(machine, RuntimeError::NoSuccessReturned));
        }

        let root_mark = machine.rust_roots_mark();
        register_result_roots(machine, &results, &result_layout);
        let _roots = TemporaryRoots {
            machine,
            mark: root_mark,
        };
        if options.collect_before_observation {
            collect_on(machine, vmctx, old_space, 0)?;
        }
        let result_reps = result_contract
            .returned_reps()
            .ok_or_else(|| runtime_error(machine, RuntimeError::NoSuccessReturned))?;
        let _scope = OldSpaceScope::new(machine, old_space)?;
        let result_words = results.snapshot();
        let seeds =
            match super::observe::snapshot_results(&result_words, result_reps, &result_layout) {
                Ok(seeds) => seeds,
                Err(error @ super::ObservationFailure::Integrity(_)) => {
                    machine.set_first_cause(crate::host_fns::bad_pointer());
                    return Err(runtime_error_from_machine_or_observation(machine, error));
                }
                Err(error) => return Err(error.into()),
            };
        let values = match super::forcing::observe_results(
            machine,
            self.program.get(),
            vmctx,
            statics,
            descriptor_registry,
            old_space,
            &seeds,
            options.observation_budget,
            crate::observation::BudgetPolicy::Complete,
        ) {
            Ok(values) => values,
            Err(ExecutionError::Observation(error @ super::ObservationFailure::Integrity(_))) => {
                machine.set_first_cause(crate::host_fns::bad_pointer());
                return Err(runtime_error_from_machine_or_observation(machine, error));
            }
            Err(error) => return Err(error),
        };
        cpu.finish()
            .map_err(|cause| runtime_error(machine, cause))?;
        Ok(RunResult {
            values,
            collections: machine.gc_generation().saturating_sub(collections_before),
        })
    }
}

impl Drop for PreparedMachine<'_> {
    fn drop(&mut self) {
        // Exclusive terminal ownership admits no further collector or native
        // call. Detach all registrations while every cell/root block remains
        // alive, then destroy cell owners against empty registries in linear
        // time. Heap and compiled metadata are released only afterward.
        self.machine.clear_persistent_roots();
        self.machine.clear_stowed_roots();
        drop(std::mem::take(&mut self.handles));
        self.machine.clear_prepared_old_space();
        self.machine.clear_rust_roots();
        for (start, end) in self.machine.old_space_arena_ranges() {
            self.machine.retire_old_space_arena(start, end);
        }
        self.machine.free_session_heap();
        self.machine.clear_stack_map_registry();
        self.machine.clear_cancel_flag();
        self.machine.clear_prepared_entries();
        self.vmctx.machine_state = std::ptr::null_mut();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host_fns::RuntimeError;
    use crate::machine_state::MachineDisposition;
    use crate::prepared_program::entry_tests::caf_program;
    use crate::prepared_program::{
        ExecutionError, PreparedCallOptions, PreparedMachineOptions, RunOptions,
    };
    use tidepool_heap::execution_descriptor::DescriptorTraceError;
    use tidepool_repr::execution_schema::{
        link_program, parse_program, testing, Alternative, AlternativePattern, Architecture, Atom,
        CaseKind, CheckedLayout, ConstructorDecl, ConstructorId, DecodeLimits, Endianness,
        ExprFrame, FieldLayout, GlobalDecl, GlobalId, Group, HeapBinding, HeapRhs, ImportedValue,
        MachineImports, ProgramRequirements, ResultContract, RuntimeRep, ScalarLiteral, Signature,
        SignatureId, SymbolIdentity, TargetDescriptor, TopBinding, UpdatePolicy, ValueId, ValueRef,
        EXECUTION_ABI_VERSION, SCHEMA_VERSION,
    };

    fn machine() -> (PreparedMachine<'static>, ProgramId) {
        PreparedMachine::new(
            caf_program(0, false, UpdatePolicy::Memoize),
            PreparedMachineOptions {
                nursery_bytes: RunOptions::default().nursery_bytes,
            },
        )
        .expect("prepared machine")
    }

    fn language_failure_program() -> CompiledProgram {
        let mut wire = super::super::no_success_tests::raised_caf();
        wire.signatures.push(Signature {
            arguments: vec![],
            results: ResultContract::Returns(vec![RuntimeRep::Int(64)]),
        });
        wire.signatures.push(Signature {
            arguments: vec![RuntimeRep::LiftedRef],
            results: ResultContract::Returns(vec![RuntimeRep::Int(64)]),
        });
        wire.expressions
            .nodes
            .push(ExprFrame::Return(vec![Atom::Scalar(ScalarLiteral::Int {
                bits: 64,
                bytes: 7_i64.to_be_bytes().to_vec(),
            })]));
        wire.bindings.push(Group::NonRecursive(TopBinding {
            identity: testing::identity("PreparedMachine", "success"),
            binding: HeapBinding {
                id: ValueId(2),
                rhs: HeapRhs::Function {
                    signature: SignatureId(2),
                    parameters: vec![],
                    captures: vec![],
                    body: 1,
                },
            },
        }));
        wire.expressions
            .nodes
            .push(ExprFrame::Return(vec![Atom::Scalar(ScalarLiteral::Int {
                bits: 64,
                bytes: 7_i64.to_be_bytes().to_vec(),
            })]));
        wire.bindings.push(Group::NonRecursive(TopBinding {
            identity: testing::identity("PreparedMachine", "managed"),
            binding: HeapBinding {
                id: ValueId(3),
                rhs: HeapRhs::Function {
                    signature: SignatureId(3),
                    parameters: vec![ValueId(77)],
                    captures: vec![],
                    body: 2,
                },
            },
        }));
        let prepared = testing::prepare(wire).expect("language failure fixture");
        let linked =
            tidepool_repr::execution_schema::link_program(prepared, &MachineImports::default())
                .expect("language failure fixture links");
        CompiledProgram::compile(&linked).expect("language failure fixture compiles")
    }

    fn managed_roundtrip_program() -> CompiledProgram {
        let mut wire = testing::wire_program();
        wire.signatures[0].results = ResultContract::Returns(vec![RuntimeRep::LiftedRef]);
        wire.signatures.push(Signature {
            arguments: vec![RuntimeRep::LiftedRef],
            results: ResultContract::Returns(vec![RuntimeRep::LiftedRef]),
        });
        wire.constructors.push(ConstructorDecl {
            identity: tidepool_repr::execution_schema::testing::constructor_identity(
                testing::identity("PreparedMachine", "Unit"),
                testing::identity("PreparedMachine", "Unit"),
            ),
            host_id: tidepool_repr::DataConId(990),
            result_rep: RuntimeRep::LiftedRef,
            tag: 1,
            family_size: 1,
            field_reps: vec![],
            strict_fields: vec![],
            layout: CheckedLayout {
                fields: vec![],
                alignment: 1,
                payload_size: 0,
                root_mask: vec![],
            },
        });
        wire.expressions.nodes[0] = ExprFrame::Construct {
            constructor: ConstructorId(0),
            fields: vec![],
        };
        wire.expressions
            .nodes
            .push(ExprFrame::Return(vec![Atom::Ref(ValueRef::Local(
                ValueId(99),
            ))]));
        let mut body = 1;
        for id in 0..32 {
            wire.expressions.nodes.push(ExprFrame::Let {
                bindings: Group::NonRecursive(HeapBinding {
                    id: ValueId(100 + id),
                    rhs: HeapRhs::Constructor {
                        constructor: ConstructorId(0),
                        fields: vec![],
                    },
                }),
                body,
            });
            body = wire.expressions.nodes.len() - 1;
        }
        wire.bindings = vec![
            Group::NonRecursive(TopBinding {
                identity: testing::identity("PreparedMachine", "producer"),
                binding: HeapBinding {
                    id: ValueId(0),
                    rhs: HeapRhs::Thunk {
                        signature: SignatureId(0),
                        update: UpdatePolicy::Memoize,
                        captures: vec![],
                        body: 0,
                    },
                },
            }),
            Group::NonRecursive(TopBinding {
                identity: testing::identity("PreparedMachine", "consumer"),
                binding: HeapBinding {
                    id: ValueId(1),
                    rhs: HeapRhs::Function {
                        signature: SignatureId(1),
                        parameters: vec![ValueId(99)],
                        captures: vec![],
                        body,
                    },
                },
            }),
        ];
        let prepared = testing::prepare(wire).expect("roundtrip fixture");
        let linked =
            tidepool_repr::execution_schema::link_program(prepared, &MachineImports::default())
                .expect("roundtrip links");
        CompiledProgram::compile(&linked).expect("roundtrip compiles")
    }

    fn outer_with_function_field_program() -> CompiledProgram {
        let mut wire = testing::wire_program();
        wire.signatures[0].results = ResultContract::Returns(vec![RuntimeRep::LiftedRef]);
        wire.signatures.push(Signature {
            arguments: vec![],
            results: ResultContract::Returns(vec![RuntimeRep::LiftedRef]),
        });
        wire.constructors.push(ConstructorDecl {
            identity: tidepool_repr::execution_schema::testing::constructor_identity(
                testing::identity("PreparedOuter", "Envelope"),
                testing::identity("PreparedOuter", "Envelope"),
            ),
            host_id: tidepool_repr::DataConId(991),
            result_rep: RuntimeRep::LiftedRef,
            tag: 1,
            family_size: 1,
            field_reps: vec![RuntimeRep::LiftedRef, RuntimeRep::LiftedRef],
            strict_fields: vec![false, false],
            layout: CheckedLayout {
                fields: vec![
                    FieldLayout {
                        rep: RuntimeRep::LiftedRef,
                        offset: 0,
                    },
                    FieldLayout {
                        rep: RuntimeRep::LiftedRef,
                        offset: 8,
                    },
                ],
                alignment: 8,
                payload_size: 16,
                root_mask: vec![true, true],
            },
        });
        wire.constructors.push(ConstructorDecl {
            identity: tidepool_repr::execution_schema::testing::constructor_identity(
                testing::identity("PreparedOuter", "Unit"),
                testing::identity("PreparedOuter", "Unit"),
            ),
            host_id: tidepool_repr::DataConId(992),
            result_rep: RuntimeRep::LiftedRef,
            tag: 1,
            family_size: 1,
            field_reps: vec![],
            strict_fields: vec![],
            layout: CheckedLayout {
                fields: vec![],
                alignment: 1,
                payload_size: 0,
                root_mask: vec![],
            },
        });
        wire.expressions.nodes = vec![
            ExprFrame::Construct {
                constructor: ConstructorId(0),
                fields: vec![
                    Atom::Ref(ValueRef::Local(ValueId(1))),
                    Atom::Ref(ValueRef::Local(ValueId(2))),
                ],
            },
            ExprFrame::Construct {
                constructor: ConstructorId(1),
                fields: vec![],
            },
            ExprFrame::Construct {
                constructor: ConstructorId(1),
                fields: vec![],
            },
        ];
        wire.bindings = vec![
            Group::NonRecursive(TopBinding {
                identity: testing::identity("PreparedOuter", "producer"),
                binding: HeapBinding {
                    id: ValueId(0),
                    rhs: HeapRhs::Thunk {
                        signature: SignatureId(0),
                        update: UpdatePolicy::Memoize,
                        captures: vec![],
                        body: 0,
                    },
                },
            }),
            Group::NonRecursive(TopBinding {
                identity: testing::identity("PreparedOuter", "continuation"),
                binding: HeapBinding {
                    id: ValueId(1),
                    rhs: HeapRhs::Function {
                        signature: SignatureId(1),
                        parameters: vec![],
                        captures: vec![],
                        body: 1,
                    },
                },
            }),
            Group::NonRecursive(TopBinding {
                identity: testing::identity("PreparedOuter", "unforced"),
                binding: HeapBinding {
                    id: ValueId(2),
                    rhs: HeapRhs::Thunk {
                        signature: SignatureId(0),
                        update: UpdatePolicy::SingleEntry,
                        captures: vec![],
                        body: 2,
                    },
                },
            }),
        ];
        let prepared = testing::prepare(wire).expect("prepared outer fixture");
        let linked =
            tidepool_repr::execution_schema::link_program(prepared, &MachineImports::default())
                .expect("prepared outer fixture links");
        CompiledProgram::compile(&linked).expect("prepared outer fixture compiles")
    }

    fn freer_retention_program() -> (CompiledProgram, ValueId, DataConId) {
        let requirements = ProgramRequirements {
            schema_version: SCHEMA_VERSION,
            projection_profile: "ghc-9.12-prepared-stg".into(),
            toolchain: "ghc-9.12.2".into(),
            execution_abi_version: EXECUTION_ABI_VERSION,
            target: TargetDescriptor {
                architecture: Architecture::X86_64,
                endianness: Endianness::Little,
                pointer_width: 64,
                word_width: 64,
                abi: "sysv64".into(),
                features: vec![],
            },
        };
        let prepared = parse_program(
            &tidepool_test_data::prepared_resources::read_target(
                "TIDEPOOL_FREER_RETENTION_FIXTURE_DIR",
                "freerRequest",
            ),
            &requirements,
            DecodeLimits::default(),
        )
        .expect("FreerRetention artifact parses");
        let entry = prepared.entry();
        let effect = prepared
            .constructors()
            .iter()
            .find(|constructor| constructor.identity.symbol.occurrence == "E")
            .expect("FreerRetention artifact includes the real freer E constructor")
            .host_id;
        let linked = link_program(prepared, &MachineImports::default())
            .expect("FreerRetention artifact links");
        (
            CompiledProgram::compile(&linked).expect("FreerRetention artifact compiles"),
            entry,
            effect,
        )
    }

    /// Minimal closed CAF program returning a distinct nullary constructor,
    /// compiled against an explicit base so two of these can install side by
    /// side on one machine.
    fn base_program(host_id: u64) -> tidepool_repr::execution_schema::LinkedProgram {
        let mut wire = testing::wire_program();
        wire.signatures[0].results = ResultContract::Returns(vec![RuntimeRep::LiftedRef]);
        // One identity per host id: two programs on one machine may not
        // declare the same constructor identity differently.
        let unit = format!("Unit{host_id}");
        wire.constructors.push(ConstructorDecl {
            identity: tidepool_repr::execution_schema::testing::constructor_identity(
                testing::identity("MachineMulti", &unit),
                testing::identity("MachineMulti", &unit),
            ),
            host_id: tidepool_repr::DataConId(host_id),
            result_rep: RuntimeRep::LiftedRef,
            tag: 1,
            family_size: 1,
            field_reps: vec![],
            strict_fields: vec![],
            layout: CheckedLayout {
                fields: vec![],
                alignment: 1,
                payload_size: 0,
                root_mask: vec![],
            },
        });
        wire.expressions.nodes[0] = ExprFrame::Construct {
            constructor: ConstructorId(0),
            fields: vec![],
        };
        let Group::NonRecursive(top) = &mut wire.bindings[0] else {
            unreachable!()
        };
        top.binding.rhs = HeapRhs::Thunk {
            signature: SignatureId(0),
            update: UpdatePolicy::Memoize,
            captures: vec![],
            body: 0,
        };
        let prepared = testing::prepare(wire).expect("base_program fixture");
        link_program(prepared, &MachineImports::default()).expect("base_program fixture links")
    }

    fn versioned_family_wire(
        revision: u8,
        host: u64,
    ) -> tidepool_repr::execution_schema::WireProgram {
        let mut wire = testing::wire_program();
        wire.signatures[0].results = ResultContract::Returns(vec![RuntimeRep::LiftedRef]);
        let family = testing::identity("RetainedVersions", "Family");
        let mut sibling = ConstructorDecl {
            identity: testing::constructor_identity(
                testing::identity("RetainedVersions", "Sibling"),
                family.clone(),
            ),
            host_id: DataConId(host),
            result_rep: RuntimeRep::LiftedRef,
            tag: 1,
            family_size: 2,
            field_reps: vec![],
            strict_fields: vec![],
            layout: CheckedLayout {
                fields: vec![],
                alignment: 1,
                payload_size: 0,
                root_mask: vec![],
            },
        };
        sibling.identity.family.version =
            tidepool_repr::execution_schema::TypeVersion::GhcAbi([revision; 16]);
        let mut changed = sibling.clone();
        changed.identity.symbol.occurrence = "Changed".into();
        changed.host_id.0 += 1;
        changed.tag = 2;
        let rep = if revision == 0 {
            RuntimeRep::Int(64)
        } else {
            RuntimeRep::Word(64)
        };
        changed.field_reps = vec![rep];
        changed.strict_fields = vec![true];
        changed.layout = CheckedLayout {
            fields: vec![FieldLayout { rep, offset: 0 }],
            alignment: 8,
            payload_size: 8,
            root_mask: vec![false],
        };
        wire.constructors = vec![sibling, changed];
        wire.expressions.nodes[0] = ExprFrame::Construct {
            constructor: ConstructorId(0),
            fields: vec![],
        };
        let Group::NonRecursive(top) = &mut wire.bindings[0] else {
            unreachable!()
        };
        top.binding.rhs = HeapRhs::Thunk {
            signature: SignatureId(0),
            update: UpdatePolicy::Memoize,
            captures: vec![],
            body: 0,
        };
        wire
    }

    fn versioned_family_program(revision: u8) -> tidepool_repr::execution_schema::LinkedProgram {
        link_program(
            testing::prepare(versioned_family_wire(
                revision,
                62000 + u64::from(revision) * 2,
            ))
            .unwrap(),
            &MachineImports::default(),
        )
        .unwrap()
    }

    #[test]
    fn only_movable_top_slots_are_persistent_for_single_and_batch_installs() {
        let options = PreparedMachineOptions { nursery_bytes: 512 };
        let image = Arc::new(managed_roundtrip_program());

        assert!(image.top_slots.len() > image.heap_top_specs.len());
        let slot = image.top_slots[&ValueId(1)];
        let expected = image.heap_top_specs.len();
        assert!(expected > 0);
        let (mut machine, first) =
            PreparedMachine::new_shared(Arc::clone(&image), options).unwrap();
        let second = machine
            .install_shared(Arc::clone(&image), ImportBindings::new())
            .unwrap();
        let batch = machine
            .install_shared_batch(vec![
                BatchProgram {
                    image: Arc::clone(&image),
                    imports: Vec::new(),
                },
                BatchProgram {
                    image,
                    imports: Vec::new(),
                },
            ])
            .unwrap();
        assert_eq!(machine.persistent_roots_count(first), expected);
        assert_eq!(machine.persistent_roots_count(second), expected);
        assert_eq!(machine.persistent_roots_count(batch[0]), expected);
        assert_eq!(machine.persistent_roots_count(batch[1]), expected);
        assert_eq!(machine.total_persistent_roots(), 4 * expected);
        machine.pin(batch[0]).unwrap();
        machine.pin(batch[1]).unwrap();

        let static_entry = machine.top_words(batch[0])[slot];
        let collected = machine.collect_major(machine.quiesce().unwrap()).unwrap();
        assert_eq!(collected.programs, [first, second]);
        assert_eq!(machine.total_persistent_roots(), 2 * expected);
        assert_eq!(machine.top_words(batch[0])[slot], static_entry);
        machine.retain_top(batch[0], ValueId(0)).unwrap();
        machine.retain_top(batch[1], ValueId(0)).unwrap();
    }

    #[test]
    fn batch_constructor_admission_preserves_order_and_reuses_machine_rows() {
        let mut machine = PreparedMachine::empty(PreparedMachineOptions {
            nursery_bytes: RunOptions::default().nursery_bytes,
        })
        .unwrap();
        let image = |revision| {
            let prepared = testing::prepare(versioned_family_wire(revision, 62000)).unwrap();
            Arc::new(CompiledProgram::compile_prepared_definitions(&prepared).unwrap())
        };
        let a = image(0);
        let b = image(1);
        let member = |image: &Arc<CompiledProgram>| BatchProgram {
            image: Arc::clone(image),
            imports: Vec::new(),
        };
        let host_id = DataConId(62000);
        for (first, second) in [(&a, &b), (&b, &a)] {
            let error = machine
                .install_shared_batch(vec![member(first), member(first), member(second)])
                .unwrap_err();
            let ExecutionError::HostIdConflict {
                host_id: refused,
                identity,
                existing,
            } = error
            else {
                panic!("expected a conflict within the incoming batch")
            };
            assert_eq!(refused, host_id);
            assert_eq!(*existing, first.interned_constructors[0].0.identity);
            assert_eq!(*identity, second.interned_constructors[0].0.identity);
            assert!(machine.interner.by_host(host_id).is_none());
            assert_eq!(machine.residency().programs, 0);
        }
        machine.fail_catalog_after_stage = true;
        assert!(machine.install_shared_batch(vec![member(&a)]).is_err());
        assert!(machine.interner.by_host(host_id).is_none());
        machine.fail_catalog_after_stage = false;
        machine.install_shared_batch(vec![member(&a)]).unwrap();
        // The descriptor itself is globally shared. Check the machine-owned
        // declaration storage independently of that descriptor.
        let storage = |machine: &PreparedMachine<'_>| {
            machine
                .interner
                .by_host(host_id)
                .unwrap()
                .0
                .identity
                .symbol
                .occurrence
                .as_ptr()
        };
        let before = storage(&machine);
        machine.install_shared_batch(vec![member(&a)]).unwrap();
        assert_eq!(storage(&machine), before);
        assert!(matches!(
            machine.install_shared_batch(vec![member(&b)]),
            Err(ExecutionError::HostIdConflict { .. })
        ));
        assert_eq!(storage(&machine), before);
        assert_eq!(machine.residency().programs, 2);
    }

    #[test]
    fn retained_type_versions_coexist_and_transfer_after_the_old_image_retires() {
        let options = PreparedMachineOptions {
            nursery_bytes: RunOptions::default().nursery_bytes,
        };
        let a = versioned_family_program(0);
        let b = versioned_family_program(1);
        let (mut source, program_a) = PreparedMachine::new(first(&a), options).unwrap();
        let program_b = install_linked(&mut source, &b, ImportBindings::new()).unwrap();
        let b_top = source.retain_top(program_b, ValueId(0)).unwrap();
        let call = PreparedCallOptions {
            observation_budget: 100,
            collect_before_observation: false,
        };
        let old = source
            .run_entry_retained(program_a, ValueId(0), &[], call, RealmId::ROOT)
            .unwrap();
        let [PreparedResult::Managed(old)] = old.values.as_slice() else {
            panic!("managed A sibling")
        };
        let old = *old;
        let current = source
            .run_entry(program_b, ValueId(0), &[], call, RealmId::ROOT)
            .unwrap();
        assert!(
            matches!(current.values.as_slice(), [HaskellValue::Con(DataConId(62002), fields)] if fields.is_empty())
        );
        let descriptor_a = source.interner.by_host(DataConId(62000)).unwrap().1.clone();
        let descriptor_b = source.interner.by_host(DataConId(62002)).unwrap().1.clone();
        assert!(
            !Arc::ptr_eq(&descriptor_a, &descriptor_b),
            "unchanged sibling belongs to its changed family"
        );

        let retired = source.collect_major(source.quiesce().unwrap()).unwrap();
        assert!(retired.programs.contains(&program_a));
        assert!(!retired.programs.contains(&program_b));
        let parcel = source.export_parcel(old).unwrap();
        assert!(
            parcel.images().is_empty(),
            "A's constructor survives without its code image"
        );
        assert_eq!(parcel.constructors().len(), 1);

        let (mut destination, destination_b) = PreparedMachine::new(first(&b), options).unwrap();
        assert!(Arc::ptr_eq(
            &descriptor_b,
            &destination.interner.by_host(DataConId(62002)).unwrap().1
        ));
        let arrived = destination
            .import_parcel(parcel, RealmId::ROOT)
            .unwrap()
            .value;
        drop(source);
        assert!(
            matches!(destination.observe_handle(destination_b, arrived, 100).unwrap(), HaskellValue::Con(DataConId(62000), ref fields) if fields.is_empty())
        );
        assert!(
            matches!(destination.run_entry(destination_b, ValueId(0), &[], call, RealmId::ROOT).unwrap().values.as_slice(), [HaskellValue::Con(DataConId(62002), fields)] if fields.is_empty())
        );
        assert!(destination.release(arrived));
        let _ = b_top;
    }

    #[test]
    fn ownerless_parcel_constructor_collisions_refuse_before_mutation_and_remain_visible_to_install(
    ) {
        let options = PreparedMachineOptions {
            nursery_bytes: RunOptions::default().nursery_bytes,
        };
        let call = PreparedCallOptions {
            observation_budget: 100,
            collect_before_observation: false,
        };
        let a = versioned_family_program(0);
        let collision_b = link_program(
            testing::prepare(versioned_family_wire(1, 62000)).unwrap(),
            &MachineImports::default(),
        )
        .unwrap();
        let (mut source, producer) = PreparedMachine::new(first(&a), options).unwrap();
        let result = source
            .run_entry_retained(producer, ValueId(0), &[], call, RealmId::ROOT)
            .unwrap();
        let [PreparedResult::Managed(value)] = result.values.as_slice() else {
            panic!("A constructor")
        };
        let value = *value;
        assert!(source
            .collect_major(source.quiesce().unwrap())
            .unwrap()
            .programs
            .contains(&producer));
        let parcel = source.export_parcel(value).unwrap();
        assert!(parcel.images().is_empty());
        let (mut refusing, b) = PreparedMachine::new(first(&collision_b), options).unwrap();
        let before = (
            refusing.handle_count(),
            refusing.descriptors.len(),
            refusing.descriptor_registry.len(),
            refusing.residency().programs,
        );
        let declaration = refusing
            .interner
            .by_host(DataConId(62000))
            .unwrap()
            .0
            .clone();
        assert!(matches!(
            refusing.import_parcel(parcel, RealmId::ROOT),
            Err(ExecutionError::HostIdConflict {
                host_id: DataConId(62000),
                ..
            })
        ));
        assert_eq!(
            before,
            (
                refusing.handle_count(),
                refusing.descriptors.len(),
                refusing.descriptor_registry.len(),
                refusing.residency().programs
            )
        );
        assert_eq!(
            &refusing.interner.by_host(DataConId(62000)).unwrap().0,
            &declaration
        );
        refusing
            .run_entry(b, ValueId(0), &[], call, RealmId::ROOT)
            .unwrap();

        let (mut accepting, base) = machine();
        let arrived = accepting
            .import_parcel(source.export_parcel(value).unwrap(), RealmId::ROOT)
            .unwrap()
            .value;
        assert_eq!(
            accepting
                .interner
                .by_host(DataConId(62000))
                .unwrap()
                .0
                .identity,
            versioned_family_wire(0, 62000).constructors[0].identity
        );
        assert!(matches!(
            accepting.install_program(first(&collision_b), ImportBindings::new()),
            Err(ExecutionError::HostIdConflict {
                host_id: DataConId(62000),
                ..
            })
        ));
        assert!(
            matches!(accepting.observe_handle(base, arrived, 100).unwrap(), HaskellValue::Con(DataConId(62000), ref fields) if fields.is_empty())
        );
        let reexported = accepting.export_parcel(arrived).unwrap();
        assert!(reexported.images().is_empty());
        let (mut final_machine, final_base) = machine();
        let final_value = final_machine
            .import_parcel(reexported, RealmId::ROOT)
            .unwrap()
            .value;
        assert!(
            matches!(final_machine.observe_handle(final_base, final_value, 100).unwrap(), HaskellValue::Con(DataConId(62000), ref fields) if fields.is_empty())
        );
    }

    #[test]
    fn algebraic_named_case_refuses_an_old_same_layout_sibling_even_with_a_default() {
        let mut wire = versioned_family_wire(1, 62002);
        let family = wire.constructors[0].identity.family.clone();
        wire.signatures[0] = Signature {
            arguments: vec![RuntimeRep::LiftedRef],
            results: ResultContract::Returns(vec![RuntimeRep::Int(64)]),
        };
        wire.expressions.nodes = vec![
            ExprFrame::Return(vec![Atom::Ref(ValueRef::Local(ValueId(99)))]),
            ExprFrame::Return(vec![Atom::Scalar(ScalarLiteral::Int {
                bits: 64,
                bytes: 42_i64.to_be_bytes().to_vec(),
            })]),
            ExprFrame::Return(vec![Atom::Scalar(ScalarLiteral::Int {
                bits: 64,
                bytes: 99_i64.to_be_bytes().to_vec(),
            })]),
            ExprFrame::Case {
                scrutinee: 0,
                binder: ValueId(100),
                scrutinee_results: ResultContract::Returns(vec![RuntimeRep::LiftedRef]),
                kind: CaseKind::Algebraic(family),
                alternatives: vec![
                    Alternative {
                        pattern: AlternativePattern::Constructor(ConstructorId(0)),
                        binders: vec![],
                        body: 1,
                    },
                    Alternative {
                        pattern: AlternativePattern::Default,
                        binders: vec![],
                        body: 2,
                    },
                ],
            },
        ];
        let Group::NonRecursive(top) = &mut wire.bindings[0] else {
            unreachable!()
        };
        top.binding.rhs = HeapRhs::Function {
            signature: SignatureId(0),
            parameters: vec![ValueId(99)],
            captures: vec![],
            body: 3,
        };
        let case =
            link_program(testing::prepare(wire).unwrap(), &MachineImports::default()).unwrap();
        let options = PreparedMachineOptions {
            nursery_bytes: RunOptions::default().nursery_bytes,
        };
        let call = PreparedCallOptions {
            observation_budget: 100,
            collect_before_observation: false,
        };
        let (mut source, a) =
            PreparedMachine::new(first(&versioned_family_program(0)), options).unwrap();
        let b = install_linked(
            &mut source,
            &versioned_family_program(1),
            ImportBindings::new(),
        )
        .unwrap();
        let case = install_linked(&mut source, &case, ImportBindings::new()).unwrap();
        let old = source
            .run_entry_retained(a, ValueId(0), &[], call, RealmId::ROOT)
            .unwrap();
        let current = source
            .run_entry_retained(b, ValueId(0), &[], call, RealmId::ROOT)
            .unwrap();
        let [PreparedResult::Managed(old)] = old.values.as_slice() else {
            panic!("A")
        };
        let [PreparedResult::Managed(current)] = current.values.as_slice() else {
            panic!("B")
        };
        assert!(matches!(
            source.run_entry_retained(
                case,
                ValueId(0),
                &[PreparedInput::Managed(*old)],
                call,
                RealmId::ROOT
            ),
            Err(ExecutionError::Runtime(_))
        ));
        assert!(matches!(
            source
                .run_entry_retained(
                    case,
                    ValueId(0),
                    &[PreparedInput::Managed(*current)],
                    call,
                    RealmId::ROOT
                )
                .unwrap()
                .values
                .as_slice(),
            [PreparedResult::Scalar(42)]
        ));
    }

    fn empty_static_program(mut program: CompiledProgram) -> CompiledProgram {
        program.statics =
            tidepool_heap::static_region::StaticImage::new(vec![], vec![], BTreeMap::new(), [])
                .expect("empty static image validates");
        // The fixture is installed only to exercise static ownership and
        // retirement. Its generated entry is intentionally never invoked.
        program.top_slots.clear();
        program.heap_top_specs.clear();
        program
    }

    #[test]
    fn empty_static_programs_share_no_catalog_entry_and_retire() {
        let first = empty_static_program(first(&base_program(12_001)));
        let (mut machine, first_id) =
            PreparedMachine::new(first, PreparedMachineOptions { nursery_bytes: 128 })
                .expect("first empty static program installs");
        let second = machine
            .compile_for_install(&base_program(12_002))
            .expect("second empty static program compiles");
        let second_id = machine
            .install_program(empty_static_program(second), ImportBindings::new())
            .expect("second empty static program installs");
        assert_eq!(machine.residency().static_regions, 0);

        let receipt = machine
            .collect_major(machine.quiesce().expect("quiescent"))
            .expect("empty static programs retire");
        assert_eq!(receipt.programs, vec![first_id, second_id]);
        assert_eq!(machine.residency().static_regions, 0);
    }

    #[test]
    fn cancellation_is_recoverable_before_a_following_entry() {
        let (mut machine, program) = machine();
        let realm = RealmId::fresh();
        machine.realm_cancel_handle(realm).cancel();

        let error = machine
            .run_entry(
                program,
                ValueId(0),
                &[],
                PreparedCallOptions {
                    observation_budget: RunOptions::default().observation_budget,
                    collect_before_observation: false,
                },
                realm,
            )
            .expect_err("cancelled entry must not publish a result");
        assert!(matches!(
            error,
            ExecutionError::Runtime(failure)
                if failure.cause == RuntimeError::Cancelled
                    && failure.disposition == MachineDisposition::Reusable
        ));
        assert_eq!(machine.disposition(), MachineDisposition::Reusable);

        let result = machine
            .run_entry(
                program,
                ValueId(0),
                &[],
                PreparedCallOptions {
                    observation_budget: RunOptions::default().observation_budget,
                    collect_before_observation: false,
                },
                RealmId::ROOT,
            )
            .expect("a settled cancellation must leave the machine reusable");
        assert_eq!(result.values.len(), 1);
        assert_eq!(machine.disposition(), MachineDisposition::Reusable);
    }

    #[test]
    fn stack_query_refusal_enters_no_generated_code_and_leaves_machine_reusable() {
        let (mut machine, program) = machine();
        let options = PreparedCallOptions {
            observation_budget: 0,
            collect_before_observation: false,
        };
        let before = machine.machine.gc_generation();
        machine.machine.fail_next_native_stack_query.set(true);
        let error = machine
            .run_entry_retained(program, ValueId(0), &[], options, RealmId::ROOT)
            .unwrap_err();
        assert!(matches!(error, ExecutionError::Runtime(failure)
            if failure.cause == RuntimeError::StackOverflow && failure.disposition == MachineDisposition::Reusable));
        assert_eq!(machine.machine.native_entries.get(), 0);
        assert_eq!(machine.machine.gc_generation(), before);
        assert_eq!(machine.handle_count(), 0);
        assert!(machine.machine.native_stack.borrow().is_none());
        machine.quiesce().unwrap();
        let result = machine
            .run_entry_retained(program, ValueId(0), &[], options, RealmId::ROOT)
            .unwrap();
        assert_eq!(machine.machine.native_entries.get(), 1);
        assert!(machine.machine.native_stack.borrow().is_none());
        for value in result.values {
            if let PreparedResult::Managed(handle) = value {
                assert!(machine.release(handle));
            }
        }
        machine.quiesce().unwrap();
    }

    #[test]
    fn exhausted_cpu_admission_preserves_parked_frame_until_owner_close() {
        use crate::execution_cpu::{
            with_test_cpu_clock, CpuAccountingFailure, CpuSegment, ExecutionCpuBudget,
        };
        use std::time::Duration;
        let mut wire = testing::wire_program();
        wire.signatures[0] = tidepool_repr::execution_schema::Signature {
            arguments: vec![RuntimeRep::LiftedRef, RuntimeRep::LiftedRef],
            results: ResultContract::Returns(vec![RuntimeRep::LiftedRef]),
        };
        wire.expressions.nodes = vec![ExprFrame::Return(vec![Atom::Ref(ValueRef::Local(
            ValueId(2),
        ))])];
        let Group::NonRecursive(top) = &mut wire.bindings[0] else {
            unreachable!()
        };
        top.binding.rhs = HeapRhs::Function {
            signature: SignatureId(0),
            parameters: vec![ValueId(1), ValueId(2)],
            captures: vec![],
            body: 0,
        };
        let linked =
            link_program(testing::prepare(wire).unwrap(), &MachineImports::default()).unwrap();
        let (mut machine, runner) = PreparedMachine::new(
            CompiledProgram::compile(&linked).unwrap(),
            PreparedMachineOptions {
                nursery_bytes: 4096,
            },
        )
        .unwrap();
        let continuation = machine.retain_top(runner, ValueId(0)).unwrap();
        let answer = machine.retain_top(runner, ValueId(0)).unwrap();
        let realm = RealmId::fresh();
        assert!(machine.rehome_handle(continuation.raw(), realm));
        let id = machine
            .park(
                continuation,
                realm,
                None,
                ParkRequest {
                    principal: PrincipalId::SYSTEM,
                    effect_policy: EffectRunPolicy::SuspendAll,
                    live_payload: LivePayloadPolicy::None,
                    evidence: PreparedFrameEvidence {
                        reply: crate::resource_ledger::PreparedReplyEvidence::AtSite {
                            owner: runner,
                            row: 0,
                        },
                        runner,
                        resume_entry: ValueId(0),
                        continuation_rep: RuntimeRep::LiftedRef,
                    },
                },
            )
            .unwrap();
        let budget = Arc::new(ExecutionCpuBudget::new(Duration::from_nanos(100)).unwrap());
        with_test_cpu_clock(&[Ok(0), Ok(100)], || {
            assert!(CpuSegment::enter(budget.clone()).unwrap().finish().is_err());
        });
        machine.set_invocation_cpu_budget(Some(budget.clone()));
        let before = (
            machine.parked_count(),
            machine.stowed_roots_count(),
            machine.handle_count(),
            machine.machine.native_entries.get(),
        );
        let result = machine.run_parked_entry_retained(
            id,
            answer,
            PreparedCallOptions {
                observation_budget: 100,
                collect_before_observation: false,
            },
        );
        assert!(
            matches!(result, Err(ExecutionError::Runtime(ref failure)) if matches!(failure.cause, RuntimeError::CpuAccounting(CpuAccountingFailure::Exceeded(_))))
        );
        assert_eq!(
            (
                machine.parked_count(),
                machine.stowed_roots_count(),
                machine.handle_count(),
                machine.machine.native_entries.get()
            ),
            before
        );
        assert!(machine.parked(id).is_some());
        // Refusal settles only the call cause. Cleanup must work immediately,
        // while the invocation budget still retains its sticky failure.
        let retired = machine.collect_major(machine.quiesce().unwrap()).unwrap();
        assert!(retired.programs.is_empty());
        assert!(matches!(
            budget.failure(),
            Some(CpuAccountingFailure::Exceeded(_))
        ));
        assert!(machine.parked(id).is_some());
        assert_eq!(machine.close_realm(realm), (1, 0));
        machine.set_invocation_cpu_budget(None);
        let next = machine
            .run_entry_retained(
                runner,
                ValueId(0),
                &[
                    PreparedInput::Managed(answer),
                    PreparedInput::Managed(answer),
                ],
                PreparedCallOptions {
                    observation_budget: 100,
                    collect_before_observation: false,
                },
                RealmId::ROOT,
            )
            .unwrap();
        let [PreparedResult::Managed(returned)] = next.values.as_slice() else {
            panic!("resume fixture returns the managed answer");
        };
        assert!(machine.release(*returned));
        assert!(machine.release(answer));
        assert_eq!(machine.parked_count(), 0);
        assert_eq!(machine.stowed_roots_count(), 0);
    }

    #[test]
    fn invocation_cancellation_leaves_same_realm_sibling_usable_and_retirement_active() {
        let (mut machine, program) = machine();
        let realm = RealmId::fresh();
        let call = PreparedCallOptions {
            observation_budget: 0,
            collect_before_observation: false,
        };
        let invocation = Arc::new(AtomicBool::new(true));
        machine.set_invocation_cancel(Some(Arc::clone(&invocation)));
        let error = machine
            .run_entry_retained(program, ValueId(0), &[], call, realm)
            .expect_err("cancelled invocation returns no retained result");
        assert!(matches!(error, ExecutionError::Runtime(failure)
            if failure.cause == RuntimeError::Cancelled
                && failure.disposition == MachineDisposition::Reusable));
        assert!(!machine.realm_cancel_handle(realm).is_cancelled());
        assert_eq!(machine.handle_count(), 0);

        machine.set_invocation_cancel(Some(Arc::new(AtomicBool::new(false))));
        let sibling = machine
            .run_entry_retained(program, ValueId(0), &[], call, realm)
            .expect("sibling invocation sharing the resource scope can still run");
        let [PreparedResult::Managed(value)] = sibling.values.as_slice() else {
            panic!("fixture returns one retained value");
        };
        assert!(machine.release(*value));
        assert!(invocation.load(std::sync::atomic::Ordering::Relaxed));

        machine.realm_cancel_handle(realm).cancel();
        assert!(machine.cancellation_requested(realm));
        let error = machine
            .run_entry_retained(program, ValueId(0), &[], call, realm)
            .expect_err("retirement still cancels an otherwise live invocation");
        assert!(matches!(error, ExecutionError::Runtime(failure)
            if failure.cause == RuntimeError::Cancelled));
        machine.set_invocation_cancel(Some(Arc::new(AtomicBool::new(false))));
        assert!(machine.cancellation_requested(realm));
        assert_eq!(machine.handle_count(), 0);
    }

    #[test]
    fn invocation_cancellation_interrupts_active_nonallocating_backedges() {
        use tidepool_repr::execution_schema::{JoinBinding, JoinId};
        let mut wire = testing::wire_program();
        wire.signatures[0].results = ResultContract::Returns(vec![RuntimeRep::LiftedRef]);
        wire.expressions.nodes = vec![
            ExprFrame::Jump {
                join: JoinId(0),
                arguments: vec![],
            },
            ExprFrame::Jump {
                join: JoinId(0),
                arguments: vec![],
            },
            ExprFrame::LetJoins {
                bindings: Group::Recursive(vec![JoinBinding {
                    id: JoinId(0),
                    signature: SignatureId(0),
                    parameters: vec![],
                    body: 0,
                }]),
                body: 1,
            },
        ];
        let Group::NonRecursive(top) = &mut wire.bindings[0] else {
            unreachable!()
        };
        top.binding.rhs = HeapRhs::Thunk {
            signature: SignatureId(0),
            update: UpdatePolicy::Memoize,
            captures: vec![],
            body: 2,
        };
        let linked =
            link_program(testing::prepare(wire).unwrap(), &MachineImports::default()).unwrap();
        let (mut machine, program) = PreparedMachine::new(
            CompiledProgram::compile(&linked).unwrap(),
            PreparedMachineOptions {
                nursery_bytes: 4096,
            },
        )
        .unwrap();
        let cancel = Arc::new(AtomicBool::new(false));
        machine.set_invocation_cancel(Some(Arc::clone(&cancel)));
        let watchdog = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(10));
            cancel.store(true, std::sync::atomic::Ordering::SeqCst);
        });
        let error = machine
            .run_entry_retained(
                program,
                ValueId(0),
                &[],
                PreparedCallOptions {
                    observation_budget: 0,
                    collect_before_observation: false,
                },
                RealmId::ROOT,
            )
            .expect_err("backedges sample cancellation after the invocation enters");
        watchdog.join().unwrap();
        assert!(matches!(error, ExecutionError::Runtime(failure)
            if failure.cause == RuntimeError::Cancelled
                && failure.disposition == MachineDisposition::Reusable));
        assert!(!machine.realm_cancel_handle(RealmId::ROOT).is_cancelled());
        assert_eq!(machine.handle_count(), 0);
    }

    #[test]
    fn invocation_cancellation_covers_lazy_forcing_without_releasing_roots() {
        let (mut machine, program) = PreparedMachine::new(
            outer_with_function_field_program(),
            PreparedMachineOptions {
                nursery_bytes: 4096,
            },
        )
        .expect("lazy field fixture installs");
        let realm = RealmId::fresh();
        let batch = machine
            .run_entry_retained(
                program,
                ValueId(0),
                &[],
                PreparedCallOptions {
                    observation_budget: 0,
                    collect_before_observation: false,
                },
                realm,
            )
            .unwrap();
        let [PreparedResult::Managed(outer)] = batch.values.as_slice() else {
            panic!("fixture returns a constructor");
        };
        let PreparedOuter::Constructor { fields, .. } =
            machine.inspect_outer(*outer, realm).unwrap();
        let [PreparedResult::Managed(function), PreparedResult::Managed(lazy)] = fields.as_slice()
        else {
            panic!("fixture constructor retains function and lazy fields");
        };
        let handles = machine.handle_count();
        let roots = machine.total_persistent_roots();
        machine.set_invocation_cancel(Some(Arc::new(AtomicBool::new(true))));
        let error = machine
            .observe_handle(program, *lazy, 100)
            .expect_err("forcing samples invocation cancellation");
        assert!(matches!(error, ExecutionError::Runtime(failure)
            if failure.cause == RuntimeError::Cancelled));
        assert_eq!(machine.handle_count(), handles);
        assert_eq!(machine.total_persistent_roots(), roots);
        assert_eq!(machine.disposition(), MachineDisposition::Reusable);

        machine.set_invocation_cancel(None);
        assert!(
            matches!(machine.observe_handle(program, *lazy, 100).unwrap(),
            HaskellValue::Con(tidepool_repr::DataConId(992), ref fields) if fields.is_empty())
        );
        assert!(machine.release(*outer));
        assert!(machine.release(*function));
        assert!(machine.release(*lazy));
        assert_eq!(machine.handle_count(), 0);
    }

    #[test]
    fn observation_failure_is_recoverable_before_a_following_entry() {
        let (mut machine, program) = machine();
        let error = machine
            .run_entry(
                program,
                ValueId(0),
                &[],
                PreparedCallOptions {
                    observation_budget: 0,
                    collect_before_observation: false,
                },
                RealmId::ROOT,
            )
            .expect_err("bounded observation must reject a constructor at zero budget");
        assert!(matches!(
            error,
            ExecutionError::Observation(super::super::ObservationFailure::BudgetExceeded {
                limit: 0
            })
        ));
        assert_eq!(machine.disposition(), MachineDisposition::Reusable);

        let result = machine
            .run_entry(
                program,
                ValueId(0),
                &[],
                PreparedCallOptions {
                    observation_budget: RunOptions::default().observation_budget,
                    collect_before_observation: false,
                },
                RealmId::ROOT,
            )
            .expect("an observation failure must not poison the prepared machine");
        assert_eq!(result.values.len(), 1);
    }

    #[test]
    fn language_failure_is_recoverable_before_a_following_entry() {
        let (mut machine, program) = PreparedMachine::new(
            language_failure_program(),
            PreparedMachineOptions {
                nursery_bytes: RunOptions::default().nursery_bytes,
            },
        )
        .expect("prepared machine");
        let error = machine
            .run_entry(
                program,
                ValueId(0),
                &[],
                PreparedCallOptions {
                    observation_budget: RunOptions::default().observation_budget,
                    collect_before_observation: false,
                },
                RealmId::ROOT,
            )
            .expect_err("raised entry must report a language failure");
        assert!(matches!(
            error,
            ExecutionError::Runtime(failure)
                if failure.cause == RuntimeError::RaisedException
                    && failure.disposition == MachineDisposition::Reusable
        ));
        assert_eq!(machine.disposition(), MachineDisposition::Reusable);

        let result = machine
            .run_entry(
                program,
                ValueId(2),
                &[],
                PreparedCallOptions {
                    observation_budget: RunOptions::default().observation_budget,
                    collect_before_observation: false,
                },
                RealmId::ROOT,
            )
            .expect("a language failure must not poison the prepared machine");
        assert!(matches!(
            result.values.as_slice(),
            [tidepool_bridge::HaskellValue::Lit(tidepool_repr::Literal::LitInt(value))]
                if *value == 7
        ));
    }

    #[test]
    fn persistent_roots_survive_collection_between_successive_entries() {
        let (mut machine, program) = PreparedMachine::new(
            caf_program(
                0,
                false,
                tidepool_repr::execution_schema::UpdatePolicy::Memoize,
            ),
            PreparedMachineOptions {
                nursery_bytes: RunOptions::default().nursery_bytes,
            },
        )
        .expect("prepared machine");
        let initial_tops = machine.top_words(program);
        let persistent_roots = machine.persistent_roots_count(program);
        assert_eq!(persistent_roots, initial_tops.len());
        assert!(initial_tops.iter().all(|word| *word != 0));
        let first = machine
            .run_entry(
                program,
                ValueId(0),
                &[],
                PreparedCallOptions {
                    observation_budget: RunOptions::default().observation_budget,
                    collect_before_observation: false,
                },
                RealmId::ROOT,
            )
            .expect("first entry");
        let second = machine
            .run_entry(
                program,
                ValueId(0),
                &[],
                PreparedCallOptions {
                    observation_budget: RunOptions::default().observation_budget,
                    collect_before_observation: true,
                },
                RealmId::ROOT,
            )
            .expect("entry after collection");

        assert_eq!(second.collections, 1);
        assert!(matches!(
            first.values.as_slice(),
            [tidepool_bridge::HaskellValue::Con(id, fields)]
                if *id == tidepool_repr::DataConId(900) && fields.is_empty()
        ));
        assert!(matches!(
            second.values.as_slice(),
            [tidepool_bridge::HaskellValue::Con(id, fields)]
                if *id == tidepool_repr::DataConId(900) && fields.is_empty()
        ));
        assert_eq!(machine.persistent_roots_count(program), persistent_roots);
        assert!(machine.top_words(program).iter().all(|word| *word != 0));
        assert_eq!(machine.disposition(), MachineDisposition::Reusable);
    }

    #[test]
    fn machine_drop_clears_registered_roots_before_storage_drops() {
        let (machine, _program) = machine();
        let state = Rc::clone(&machine.machine);
        assert!(state.persistent_roots_count() > 0);
        drop(machine);
        assert_eq!(state.persistent_roots_count(), 0);
        assert_eq!(state.rust_roots_len(), 0);
        assert!(state.old_space_arena_ranges().is_empty());
    }

    #[test]
    fn retained_managed_result_survives_collection_and_releases() {
        let (mut machine, program) = machine();
        let batch = machine
            .run_entry_retained(
                program,
                ValueId(0),
                &[],
                PreparedCallOptions {
                    observation_budget: RunOptions::default().observation_budget,
                    collect_before_observation: true,
                },
                RealmId::ROOT,
            )
            .expect("managed result is retained before frame cleanup");
        assert!(batch.collections >= 1);
        let [PreparedResult::Managed(handle)] = batch.values.as_slice() else {
            panic!("CAF must return one retained managed value");
        };
        assert!(machine.release(*handle));
        assert!(!machine.release(*handle));
    }

    #[test]
    fn promotion_failure_classifies_the_original_persistent_sibling_root() {
        // This slot outlives the machine that registers it. The invalid target
        // is diagnostic data; neither the collector nor the capsule reads it.
        let invalid = 0xdead_0008;
        let mut corrupt = Box::new(invalid as *mut u8);
        let (mut machine, _) = machine();
        machine.machine.register_persistent_root(&mut *corrupt);
        let error = machine
            .managed_builder(|mut builder| {
                let unit = builder.constructor(DataConId(900), [])?;
                builder.finish(RealmId::ROOT, unit)
            })
            .unwrap_err();
        let ExecutionError::Runtime(failure) = error else {
            panic!("runtime failure")
        };
        let RuntimeError::IncompletePromotion(diagnostic) = &failure.cause else {
            panic!("promotion failure")
        };
        assert_eq!(failure.disposition, MachineDisposition::Unavailable);
        assert_eq!(
            diagnostic.promotion.phase,
            tidepool_heap::gc::promotion::PromotionPhase::SiblingFixup
        );
        assert_eq!(
            diagnostic.promotion.cause,
            tidepool_heap::execution_descriptor::DescriptorTraceError::InvalidManagedPointer {
                address: invalid
            }
        );
        assert!(diagnostic
            .root_classes
            .unwrap()
            .contains(crate::machine_state::GcRootClass::Persistent));
        assert_eq!(
            diagnostic.promotion.origin,
            Some(tidepool_heap::gc::raw::CopyFailureOrigin {
                edge: tidepool_heap::gc::raw::CopyEdge::Root {
                    slot: &mut *corrupt as *mut *mut u8 as usize,
                    value: invalid
                },
                indirection: None,
            })
        );
        assert_eq!(machine.machine.last_failure(), Some(failure));
        assert_eq!(
            machine.machine.root_cell_allocation_counts(),
            (0, 1),
            "the refused promotion must destroy its actually allocated candidate cell"
        );
    }

    #[test]
    fn managed_result_handle_allocation_failure_leaves_no_unowned_roots() {
        let (mut machine, program) = machine();
        let call = PreparedCallOptions {
            observation_budget: 100,
            collect_before_observation: false,
        };
        let roots_before = machine.total_persistent_roots();
        let handles_before = machine.handle_count();
        let old_bytes_before = machine.old_bytes_live();
        machine.handles.fail_next_handle_reservation = true;
        assert!(matches!(
            machine.run_entry_retained(program, ValueId(0), &[], call, RealmId::ROOT),
            Err(ExecutionError::Runtime(MachineFailure {
                cause: RuntimeError::HeapOverflow,
                disposition: MachineDisposition::Reusable,
            }))
        ));
        assert_eq!(machine.handle_count(), handles_before);
        assert_eq!(machine.total_persistent_roots(), roots_before);
        assert_eq!(machine.machine.rust_roots_len(), 0);
        assert_eq!(machine.old_bytes_live(), old_bytes_before);
        let batch = machine
            .run_entry_retained(program, ValueId(0), &[], call, RealmId::ROOT)
            .expect("allocation refusal leaves the machine reusable");
        let [PreparedResult::Managed(value)] = batch.values.as_slice() else {
            panic!("CAF returns one managed result");
        };
        assert!(machine.release(*value));
        assert_eq!(machine.total_persistent_roots(), roots_before);
    }

    #[test]
    fn root_cells_follow_handle_and_frame_history_without_retaining_released_cells() {
        let (mut machine, program) = PreparedMachine::new_shared(
            Arc::new(unlifted_parcel_program()),
            PreparedMachineOptions { nursery_bytes: 64 },
        )
        .unwrap();
        let seed = machine.retain_top(program, ValueId(2)).unwrap();
        let state = Rc::clone(&machine.machine);
        assert_eq!(state.root_cell_allocation_counts(), (1, 1));
        let seed_address = machine.handle_root(seed).unwrap().addr() as usize;
        let realm = RealmId::fresh();
        for round in 0..128 {
            let payload = machine.retain_handle_value(seed, realm).unwrap();
            let issued = state.root_cell_allocation_counts().1;
            let id = park_payload_for_test(&mut machine, program, realm, payload);
            assert_eq!(state.root_cell_allocation_counts(), (3, issued + 1));
            assert_eq!(machine.residency().root_cells, 3);
            machine.collect_major(machine.quiesce().unwrap()).unwrap();
            assert_eq!(
                machine.handle_root(seed).unwrap().addr() as usize,
                seed_address
            );
            if round % 2 == 0 {
                let raw = machine.take_live_payload_handle(id).unwrap().unwrap();
                let claimed = machine.prepared_handle_of(raw).unwrap();
                let (continuation, _) = machine.take_parked(id).unwrap();
                assert_eq!(state.root_cell_allocation_counts(), (3, issued + 1));
                assert!(machine.release(claimed));
                assert!(machine.release(continuation));
                assert!(machine.handle_root(claimed).is_none());
            } else {
                assert_eq!(machine.close_realm(realm), (1, 0));
            }
            assert_eq!(state.root_cell_allocation_counts(), (1, issued + 1));
            assert_eq!(machine.stowed_roots_count(), 0);
        }
        assert!(machine.release(seed));
        assert!(machine.handle_root(seed).is_none());
        assert_eq!(state.root_cell_allocation_counts(), (0, 257));
    }

    #[test]
    fn parked_cell_destination_refusal_keeps_the_frame_and_payload_owned() {
        let (mut machine, program) = PreparedMachine::new_shared(
            Arc::new(unlifted_parcel_program()),
            PreparedMachineOptions { nursery_bytes: 64 },
        )
        .unwrap();
        let realm = RealmId::fresh();
        let payload = machine.retain_top(program, ValueId(2)).unwrap();
        let id = park_payload_for_test(&mut machine, program, realm, payload);
        let state = Rc::clone(&machine.machine);
        let before = state.root_cell_allocation_counts();
        state.fail_next_persistent_root_reservation.set(true);
        assert!(matches!(
            machine.take_parked(id),
            Err(ExecutionError::Runtime(MachineFailure {
                cause: RuntimeError::HeapOverflow,
                disposition: MachineDisposition::Reusable
            }))
        ));
        assert_eq!(state.root_cell_allocation_counts(), before);
        assert_eq!(machine.parked_count(), 1);
        assert_eq!(machine.stowed_roots_count(), 1);
        machine.collect_major(machine.quiesce().unwrap()).unwrap();
        machine.handles.fail_next_handle_reservation = true;
        assert!(machine.take_live_payload_handle(id).is_err());
        assert_eq!(state.root_cell_allocation_counts(), before);
        assert_eq!(machine.parked_count(), 1);
        let raw = machine.take_live_payload_handle(id).unwrap().unwrap();
        assert!(machine.release(machine.prepared_handle_of(raw).unwrap()));
        let (continuation, _) = machine.take_parked(id).unwrap();
        assert!(machine.release(continuation));
        assert_eq!(state.root_cell_allocation_counts(), (0, before.1));
        let continuation = machine.retain_top(program, ValueId(2)).unwrap();
        let payload = machine.retain_top(program, ValueId(2)).unwrap();
        assert!(machine.rehome_handle(continuation.raw(), realm));
        let issued = state.root_cell_allocation_counts().1;
        state.fail_next_stowed_root_reservation.set(true);
        assert!(matches!(
            machine.park(
                continuation,
                realm,
                Some(payload),
                ParkRequest {
                    principal: PrincipalId::SYSTEM,
                    effect_policy: EffectRunPolicy::SuspendAll,
                    live_payload: LivePayloadPolicy::ValueField(0),
                    evidence: PreparedFrameEvidence {
                        reply: crate::resource_ledger::PreparedReplyEvidence::AtSite {
                            owner: program,
                            row: 0
                        },
                        runner: program,
                        resume_entry: ValueId(2),
                        continuation_rep: continuation.rep(),
                    },
                }
            ),
            Err(ExecutionError::Runtime(MachineFailure {
                cause: RuntimeError::HeapOverflow,
                disposition: MachineDisposition::Reusable,
            }))
        ));
        assert_eq!(state.root_cell_allocation_counts(), (0, issued));
        assert_eq!(machine.parked_count(), 0);
        assert!(!machine.release(continuation));
        assert!(!machine.release(payload));
    }

    #[test]
    fn terminal_root_cell_cleanup_bulk_detaches_before_large_owner_drain() {
        let (mut machine, program) = PreparedMachine::new_shared(
            Arc::new(unlifted_parcel_program()),
            PreparedMachineOptions { nursery_bytes: 64 },
        )
        .unwrap();
        let seed = machine.retain_top(program, ValueId(2)).unwrap();
        let state = Rc::clone(&machine.machine);
        for _ in 0..4096 {
            machine.retain_handle_value(seed, RealmId::ROOT).unwrap();
        }
        for _ in 0..128 {
            let payload = machine.retain_handle_value(seed, RealmId::ROOT).unwrap();
            park_payload_for_test(&mut machine, program, RealmId::ROOT, payload);
        }
        let probe_control = machine.retain_handle_value(seed, RealmId::ROOT).unwrap();
        let probes = state.root_removal_probes();
        assert!(machine.release(probe_control));
        assert!(
            state.root_removal_probes() > probes,
            "ordinary settlement must exercise the counter"
        );
        assert_eq!(state.root_cell_allocation_counts(), (4353, 4354));
        let probes = state.root_removal_probes();
        drop(machine);
        assert_eq!(state.root_cell_allocation_counts(), (0, 4354));
        assert_eq!(state.persistent_roots_count(), 0);
        assert_eq!(state.stowed_roots_count(), 0);
        assert_eq!(
            state.root_removal_probes(),
            probes,
            "terminal owner drain must search only empty registries"
        );
    }

    #[test]
    fn unavailable_machine_unwind_still_destroys_registered_cells() {
        let (mut machine, program) = self::machine();
        let state = Rc::clone(&machine.machine);
        machine.retain_top(program, ValueId(0)).unwrap();
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
            machine
                .machine
                .set_first_cause(crate::host_fns::bad_pointer());
            assert_eq!(machine.disposition(), MachineDisposition::Unavailable);
            panic!("exercise terminal unavailable unwind");
        }));
        assert!(outcome.is_err());
        assert_eq!(state.root_cell_allocation_counts(), (0, 1));
        assert_eq!(state.persistent_roots_count(), 0);
        assert_eq!(state.stowed_roots_count(), 0);
    }

    #[test]
    fn retained_handle_custody_preserves_identity_and_allocation_rollback() {
        let (mut machine, program) = machine();
        machine.pin(program).unwrap();
        let batch = machine
            .run_entry_retained(
                program,
                ValueId(0),
                &[],
                PreparedCallOptions {
                    observation_budget: RunOptions::default().observation_budget,
                    collect_before_observation: true,
                },
                RealmId::ROOT,
            )
            .unwrap();
        let [PreparedResult::Managed(source)] = batch.values.as_slice() else {
            panic!("managed result")
        };
        let source = *source;
        let count = machine.handle_count();
        let roots = machine.machine.persistent_roots_count();
        machine.handles.fail_next_handle_reservation = true;
        assert!(matches!(
            machine.retain_handle_value(source, RealmId::ROOT),
            Err(ExecutionError::Runtime(MachineFailure {
                cause: RuntimeError::HeapOverflow,
                disposition: MachineDisposition::Reusable
            }))
        ));
        assert_eq!(machine.handle_count(), count);
        assert_eq!(machine.machine.persistent_roots_count(), roots);
        assert_eq!(machine.machine.rust_roots_len(), 0);
        let retained = machine.retain_handle_value(source, RealmId::ROOT).unwrap();
        assert_ne!(retained.raw(), source.raw());
        assert_ne!(
            machine.handle_root(retained).unwrap().addr(),
            machine.handle_root(source).unwrap().addr()
        );
        assert_eq!(retained.rep, source.rep);
        assert_eq!(
            machine.handle_current_pointer(retained),
            machine.handle_current_pointer(source)
        );
        let quiescent = machine.quiesce().unwrap();
        machine.collect_major(quiescent).unwrap();
        assert_eq!(
            machine.handle_current_pointer(retained),
            machine.handle_current_pointer(source)
        );
        assert!(machine.release(retained));
        assert!(matches!(machine.inspect_retained(source.raw()).unwrap(),
            PreparedOuter::Constructor { fields, .. } if fields.is_empty()));
        let mut wrong_rep = source;
        wrong_rep.rep = RuntimeRep::UnliftedRef;
        assert!(matches!(
            machine.retain_handle_value(wrong_rep, RealmId::ROOT),
            Err(ExecutionError::UnknownPreparedHandle)
        ));
        let (mut foreign, _) = self::machine();
        assert!(matches!(
            foreign.retain_handle_value(source, RealmId::ROOT),
            Err(ExecutionError::UnknownPreparedHandle)
        ));
        let bytes = machine
            .managed_builder(|mut builder| {
                let bytes = builder.bytes(b"retained bytes")?;
                builder.finish(RealmId::ROOT, bytes)
            })
            .unwrap();
        // The generic host builder publishes lifted roots; native ByteArray#
        // results carry the unlifted representation in this same ledger.
        let root = machine
            .handles
            .take_managed_root(bytes.raw(), bytes.rep())
            .unwrap();
        let (root, _, sites) = root.into_parts();
        let bytes = PreparedHandle {
            raw: machine.handles.insert_handle_with_sites(
                root,
                RealmId::ROOT,
                RuntimeRep::UnliftedRef,
                sites,
            ),
            rep: RuntimeRep::UnliftedRef,
        };
        let duplicate = machine.retain_handle_value(bytes, RealmId::ROOT).unwrap();
        assert_eq!(duplicate.rep, bytes.rep);
        assert_eq!(
            machine.handle_current_pointer(bytes),
            machine.handle_current_pointer(duplicate)
        );
        assert!(machine.release(bytes));
        let quiescent = machine.quiesce().unwrap();
        machine.collect_major(quiescent).unwrap();
        assert!(
            matches!(machine.observe_handle(program, duplicate, RunOptions::default().observation_budget).unwrap(),
            tidepool_bridge::HaskellValue::Lit(tidepool_repr::Literal::LitByteArray(ref bytes)) if bytes == b"retained bytes")
        );
        assert!(machine.release(duplicate));
        assert!(machine.release(source));
        assert!(matches!(
            machine.retain_handle_value(source, RealmId::ROOT),
            Err(ExecutionError::UnknownPreparedHandle)
        ));
    }

    #[test]
    fn managed_inputs_reject_foreign_and_rep_mismatches_before_entry() {
        let (mut source, source_program) = machine();
        let batch = source
            .run_entry_retained(
                source_program,
                ValueId(0),
                &[],
                PreparedCallOptions {
                    observation_budget: RunOptions::default().observation_budget,
                    collect_before_observation: true,
                },
                RealmId::ROOT,
            )
            .expect("source handle");
        let [PreparedResult::Managed(handle)] = batch.values.as_slice() else {
            panic!("source result must be managed");
        };
        let (mut target, target_program) = PreparedMachine::new(
            language_failure_program(),
            PreparedMachineOptions {
                nursery_bytes: RunOptions::default().nursery_bytes,
            },
        )
        .expect("target machine");
        let options = PreparedCallOptions {
            observation_budget: RunOptions::default().observation_budget,
            collect_before_observation: false,
        };
        assert!(matches!(
            target.run_entry_retained(
                target_program,
                ValueId(3),
                &[PreparedInput::Managed(*handle)],
                options,
                RealmId::ROOT,
            ),
            Err(ExecutionError::UnknownPreparedHandle)
        ));
        let wrong_rep = PreparedHandle {
            raw: handle.raw,
            rep: RuntimeRep::UnliftedRef,
        };
        assert!(matches!(
            target.run_entry_retained(
                target_program,
                ValueId(3),
                &[PreparedInput::Managed(wrong_rep)],
                options,
                RealmId::ROOT,
            ),
            Err(ExecutionError::ArgumentRepresentation { .. })
        ));
    }

    #[test]
    fn managed_input_stays_rooted_through_collection_in_the_callee() {
        let (mut machine, program) = PreparedMachine::new(
            managed_roundtrip_program(),
            PreparedMachineOptions { nursery_bytes: 64 },
        )
        .expect("roundtrip machine");
        let options = PreparedCallOptions {
            observation_budget: RunOptions::default().observation_budget,
            collect_before_observation: false,
        };
        let producer = machine
            .run_entry_retained(program, ValueId(0), &[], options, RealmId::ROOT)
            .expect("producer result");
        let [PreparedResult::Managed(handle)] = producer.values.as_slice() else {
            panic!("producer must retain its constructor");
        };
        let consumer = machine
            .run_entry_retained(
                program,
                ValueId(1),
                &[PreparedInput::Managed(*handle)],
                options,
                RealmId::ROOT,
            )
            .expect("managed argument survives generated allocation");
        assert!(consumer.collections >= 1);
        let [PreparedResult::Managed(returned)] = consumer.values.as_slice() else {
            panic!("consumer must retain the returned managed argument");
        };
        assert!(machine.release(*handle));
        assert!(machine.release(*returned));
    }

    #[test]
    fn outer_inspection_retains_callable_fields_without_forcing_them() {
        let options = PreparedMachineOptions { nursery_bytes: 128 };
        let (mut machine, program) =
            PreparedMachine::new(outer_with_function_field_program(), options)
                .expect("prepared outer machine");
        let call = PreparedCallOptions {
            observation_budget: 0,
            collect_before_observation: true,
        };
        let produced = machine
            .run_entry_retained(program, ValueId(0), &[], call, RealmId::ROOT)
            .expect("retained outer result");
        assert!(produced.collections >= 1);
        let [PreparedResult::Managed(outer)] = produced.values.as_slice() else {
            panic!("producer must return one managed outer result");
        };
        let PreparedOuter::Constructor { identity, fields } = machine
            .inspect_outer(*outer, RealmId::ROOT)
            .expect("outer inspection must not force its callable field");
        assert_eq!(identity, tidepool_repr::DataConId(991));
        let [PreparedResult::Managed(continuation), PreparedResult::Managed(unforced)] =
            fields.as_slice()
        else {
            panic!("outer inspection must retain callable and thunk fields");
        };
        assert!(matches!(
            machine.inspect_outer(*continuation, RealmId::ROOT),
            Err(ExecutionError::Observation(
                super::super::ObservationFailure::Unobservable(
                    tidepool_heap::execution_descriptor::ObjectKind::Function
                )
            ))
        ));
        assert!(matches!(
            machine.inspect_outer(*unforced, RealmId::ROOT),
            Err(ExecutionError::Observation(
                super::super::ObservationFailure::Unobservable(
                    tidepool_heap::execution_descriptor::ObjectKind::Thunk
                )
            ))
        ));

        let PreparedOuter::Constructor { fields, .. } = machine
            .inspect_outer(*outer, RealmId::ROOT)
            .expect("source handle remains live for repeated inspection");
        let [PreparedResult::Managed(second_continuation), PreparedResult::Managed(second_unforced)] =
            fields.as_slice()
        else {
            panic!("repeated inspection must retain fresh child handles");
        };

        let (mut foreign, _foreign_program) =
            PreparedMachine::new(outer_with_function_field_program(), options)
                .expect("foreign prepared machine");
        assert!(matches!(
            foreign.inspect_outer(*outer, RealmId::ROOT),
            Err(ExecutionError::UnknownPreparedHandle)
        ));
        assert!(machine.release(*outer));
        assert!(matches!(
            machine.inspect_outer(*outer, RealmId::ROOT),
            Err(ExecutionError::UnknownPreparedHandle)
        ));
        assert!(machine.release(*continuation));
        assert!(machine.release(*unforced));
        assert!(machine.release(*second_continuation));
        assert!(machine.release(*second_unforced));
    }

    #[test]
    fn outer_inspection_refuses_an_unavailable_machine_before_handle_lookup() {
        let (mut machine, program) = machine();
        let batch = machine
            .run_entry_retained(
                program,
                ValueId(0),
                &[],
                PreparedCallOptions {
                    observation_budget: 0,
                    collect_before_observation: false,
                },
                RealmId::ROOT,
            )
            .expect("retained source handle");
        let [PreparedResult::Managed(handle)] = batch.values.as_slice() else {
            panic!("CAF must return one managed value");
        };
        machine
            .machine
            .set_first_cause(crate::host_fns::bad_pointer());
        assert!(matches!(
            machine.inspect_outer(*handle, RealmId::ROOT),
            Err(ExecutionError::Runtime(failure))
                if matches!(failure.cause, RuntimeError::BadPointer { .. })
                    && failure.disposition == MachineDisposition::Unavailable
        ));
    }

    #[test]
    fn real_freer_request_retains_its_continuation_across_another_collection() {
        let (program, entry, effect) = freer_retention_program();
        let (mut machine, program_id) = PreparedMachine::new(
            program,
            PreparedMachineOptions {
                nursery_bytes: 4096,
            },
        )
        .expect("FreerRetention machine");
        let call = PreparedCallOptions {
            observation_budget: 0,
            collect_before_observation: false,
        };
        let first = machine
            .run_entry_retained(program_id, entry, &[], call, RealmId::ROOT)
            .expect("real freer request returns a retained outer value");
        let [PreparedResult::Managed(outer)] = first.values.as_slice() else {
            panic!("FreerRetention entry must return one managed E request");
        };
        let second = machine
            .run_entry_retained(
                program_id,
                entry,
                &[],
                PreparedCallOptions {
                    collect_before_observation: true,
                    ..call
                },
                RealmId::ROOT,
            )
            .expect("second real freer request collects without losing the first");
        assert!(second.collections >= 1);
        let [PreparedResult::Managed(second_outer)] = second.values.as_slice() else {
            panic!("second FreerRetention request must also be managed");
        };
        let PreparedOuter::Constructor { identity, fields } = machine
            .inspect_outer(*outer, RealmId::ROOT)
            .expect("first E request remains rooted after the later collection");
        assert_eq!(
            identity, effect,
            "descriptor metadata, not tag, identifies E"
        );
        let continuation = match fields.last() {
            Some(PreparedResult::Managed(handle)) => *handle,
            _ => panic!("the real E continuation field must remain an opaque managed handle"),
        };
        let children: Vec<_> = fields
            .iter()
            .filter_map(|field| match field {
                PreparedResult::Managed(handle) => Some(*handle),
                PreparedResult::Void | PreparedResult::Scalar(_) => None,
            })
            .collect();
        assert!(machine.release(*outer));
        assert!(children.contains(&continuation));
        for child in children {
            assert!(machine.release(child));
        }
        assert!(machine.release(*second_outer));
    }

    #[test]
    fn one_image_installs_on_two_machines_with_their_own_root_blocks() {
        // The same compiled code runs on two machines: each allocates its own
        // instance and root block, and each block is
        // its own machine's persistent root, and a forced collection on
        // either machine leaves the other's tops untouched.
        let compiled = CompiledProgram::compile(&base_program(952)).expect("image compiles");
        let options = PreparedMachineOptions {
            nursery_bytes: RunOptions::default().nursery_bytes,
        };
        let (mut left, left_id) =
            PreparedMachine::from_borrowed(&compiled, options).expect("left installs");
        let (mut right, right_id) =
            PreparedMachine::from_borrowed(&compiled, options).expect("right installs");
        assert_eq!(left.persistent_roots_count(left_id), 1);
        assert_eq!(right.persistent_roots_count(right_id), 1);
        let left_tops = left.top_words(left_id);
        let right_tops = right.top_words(right_id);
        assert_eq!(left_tops.len(), 1);
        assert_eq!(right_tops.len(), 1);
        assert_ne!(left_tops[0], 0);
        assert_ne!(right_tops[0], 0);
        assert_ne!(
            left_tops[0], right_tops[0],
            "each machine allocates its own top"
        );

        let call = PreparedCallOptions {
            observation_budget: RunOptions::default().observation_budget,
            collect_before_observation: true,
        };
        let expect_952 = |values: &[tidepool_bridge::HaskellValue]| {
            assert!(matches!(
                values,
                [tidepool_bridge::HaskellValue::Con(id, fields)]
                    if *id == tidepool_repr::DataConId(952) && fields.is_empty()
            ));
        };
        let left_run = left
            .run_entry(left_id, ValueId(0), &[], call, RealmId::ROOT)
            .expect("left entry runs under a forced collection");
        expect_952(&left_run.values);
        assert_eq!(
            right.top_words(right_id),
            right_tops,
            "a collection on the left machine never touches the right block"
        );
        let right_run = right
            .run_entry(right_id, ValueId(0), &[], call, RealmId::ROOT)
            .expect("right entry runs under a forced collection");
        expect_952(&right_run.values);
        drop(left);
        let right_again = right
            .run_entry(right_id, ValueId(0), &[], call, RealmId::ROOT)
            .expect("the right machine outlives the left one with shared code");
        expect_952(&right_again.values);
    }

    fn evacuation_pair(
        compiled: &CompiledProgram,
    ) -> (
        (PreparedMachine<'_>, ProgramId),
        (PreparedMachine<'_>, ProgramId),
    ) {
        let options = PreparedMachineOptions {
            nursery_bytes: RunOptions::default().nursery_bytes,
        };
        (
            PreparedMachine::from_borrowed(compiled, options).expect("left installs"),
            PreparedMachine::from_borrowed(compiled, options).expect("right installs"),
        )
    }

    #[test]
    fn exported_constructor_arrives_on_another_machine_with_its_field() {
        let compiled = field_constructor_program(970);
        let ((mut left, left_id), (mut right, right_id)) = evacuation_pair(&compiled);
        let call = PreparedCallOptions {
            observation_budget: RunOptions::default().observation_budget,
            collect_before_observation: false,
        };
        left.run_entry(left_id, ValueId(0), &[], call, RealmId::ROOT)
            .expect("left evaluates its top");
        let handle = left
            .retain_top(left_id, ValueId(0))
            .expect("left retains the evaluated top");
        let budget = RunOptions::default().observation_budget;
        let before = left
            .observe_handle(left_id, handle, budget)
            .expect("left observes the value");
        assert!(matches!(
            before,
            tidepool_bridge::HaskellValue::Con(id, ref fields)
                if id == tidepool_repr::DataConId(970) && fields.len() == 1
        ));

        let parcel = left.export_parcel(handle).expect("export");
        assert!(
            parcel.bytes() > 0,
            "a heap constructor is copied, not shared"
        );
        let crate::prepared_program::ImportedParcel { value: arrived, .. } = right
            .import_parcel(parcel, RealmId::ROOT)
            .expect("right imports the parcel");
        let after = right
            .observe_handle(right_id, arrived, budget)
            .expect("right observes the imported value");
        let rendered = |value: &tidepool_bridge::HaskellValue| format!("{value:?}");
        assert_eq!(rendered(&after), rendered(&before));

        // The source is untouched: it still observes and still runs, under
        // a forced collection, and so does the destination.
        let collect = PreparedCallOptions {
            collect_before_observation: true,
            ..call
        };
        left.run_entry(left_id, ValueId(0), &[], collect, RealmId::ROOT)
            .expect("left still runs after exporting");
        assert_eq!(
            rendered(
                &left
                    .observe_handle(left_id, handle, budget)
                    .expect("left value survives its export")
            ),
            rendered(&before)
        );
        right
            .run_entry(right_id, ValueId(0), &[], collect, RealmId::ROOT)
            .expect("right runs under a forced collection with an imported arena");
        assert_eq!(
            rendered(
                &right
                    .observe_handle(right_id, arrived, budget)
                    .expect("imported value survives a collection")
            ),
            rendered(&before)
        );
        drop(left);
        assert_eq!(
            rendered(
                &right
                    .observe_handle(right_id, arrived, budget)
                    .expect("imported value outlives the exporting machine")
            ),
            rendered(&before)
        );
        assert!(right.release(arrived));
    }

    #[test]
    fn exported_static_root_is_shared_by_address() {
        // The fixture's second top is a static function. A parcel retains
        // its source instance and the receiver installs that instance beside
        // its independently created instance of the same code.
        let compiled = Arc::new(managed_roundtrip_program());
        let options = PreparedMachineOptions {
            nursery_bytes: RunOptions::default().nursery_bytes,
        };
        let (mut left, left_id) =
            PreparedMachine::new_shared(Arc::clone(&compiled), options).expect("left installs");
        let (mut right, right_id) =
            PreparedMachine::new_shared(compiled, options).expect("right installs");
        let handle = left
            .retain_top(left_id, ValueId(1))
            .expect("left retains its static function top");
        let source_address = left.handle_current_pointer(handle).unwrap();
        assert_ne!(
            left.top_words(left_id)[1],
            right.top_words(right_id)[1],
            "independent installs own different static functions"
        );
        let budget = RunOptions::default().observation_budget;
        let before = left
            .observe_handle(left_id, handle, budget)
            .expect("observe");
        assert!(matches!(
            before,
            HaskellValue::Con(id, ref fields)
                if id == crate::observation::CLOSURE_SENTINEL && fields.is_empty()
        ));
        let parcel = left.export_parcel(handle).expect("export");
        assert_eq!(parcel.bytes(), 0, "a static value is shared, never copied");
        let crate::prepared_program::ImportedParcel { value: arrived, .. } = right
            .import_parcel(parcel, RealmId::ROOT)
            .expect("right imports a static reference");
        assert_eq!(right.handle_current_pointer(arrived), Some(source_address));
        assert_eq!(
            format!(
                "{:?}",
                right
                    .observe_handle(right_id, arrived, budget)
                    .expect("observe")
            ),
            format!("{before:?}")
        );
        assert!(right.release(arrived));
    }

    #[test]
    fn a_parcel_follows_more_than_sixty_four_instances_and_runs_after_source_drop() {
        let options = PreparedMachineOptions { nursery_bytes: 128 };
        let (mut source, terminal) =
            PreparedMachine::new_shared(Arc::new(scalar_returning_function_program()), options)
                .unwrap();
        let next = testing::identity("ParcelChain", "next");
        let linked = s3_import_consumer_program(next.clone(), RuntimeRep::LiftedRef, true);
        let code = Arc::new(source.compile_for_install(&linked).unwrap());
        let mut value = source.retain_top(terminal, ValueId(0)).unwrap();
        let mut expected = vec![terminal];
        for _ in 0..70 {
            let program = source
                .install_shared(
                    Arc::clone(&code),
                    [(next.clone(), value)].into_iter().collect(),
                )
                .unwrap();
            let previous = value;
            value = source.retain_top(program, ValueId(0)).unwrap();
            assert!(source.release(previous));
            expected.push(program);
        }
        let parcel = source.export_parcel(value).unwrap();
        assert_eq!(parcel.images().len(), expected.len());
        for program in expected {
            let instance = &source.programs.attached(program).unwrap().instance;
            assert!(parcel
                .images()
                .iter()
                .any(|image| image.names_instance(instance)));
        }
        let (mut destination, scalar_call) = PreparedMachine::new_shared(
            Arc::new(CompiledProgram::compile(&scalar_dynamic_caller_program()).unwrap()),
            options,
        )
        .unwrap();
        let closure_call = install_linked(
            &mut destination,
            &closure_caller_program(),
            ImportBindings::new(),
        )
        .unwrap();
        let probes = destination.machine.root_removal_probes();
        let (live, issued) = destination.machine.root_cell_allocation_counts();
        let imported = destination.import_parcel(parcel, RealmId::ROOT).unwrap();
        assert_eq!(
            destination.machine.root_cell_allocation_counts(),
            (live + 1, issued + 1),
            "only the transferred result needs a persistent handle"
        );
        assert_eq!(destination.machine.rust_roots_len(), 0);
        assert_eq!(destination.machine.root_removal_probes(), probes);
        drop(source);
        let call = PreparedCallOptions {
            observation_budget: 100,
            collect_before_observation: true,
        };
        let mut value = imported.value;
        for _ in 0..70 {
            let result = destination
                .run_entry_retained(
                    closure_call,
                    ValueId(0),
                    &[PreparedInput::Managed(value)],
                    call,
                    RealmId::ROOT,
                )
                .unwrap();
            let [PreparedResult::Managed(next)] = result.values.as_slice() else {
                panic!("next closure")
            };
            assert!(destination.release(value));
            value = *next;
        }
        let result = destination
            .run_entry_retained(
                scalar_call,
                ValueId(0),
                &[PreparedInput::Managed(value)],
                call,
                RealmId::ROOT,
            )
            .unwrap();
        assert_eq!(result.values, vec![PreparedResult::Scalar(7)]);
        assert!(destination.release(value));
        assert_eq!(destination.handle_count(), 0);
    }

    fn parcel_binary_import_program() -> tidepool_repr::execution_schema::LinkedProgram {
        let mut wire = testing::wire_program();
        wire.signatures[0].results = ResultContract::Returns(vec![RuntimeRep::LiftedRef]);
        let mut imports = MachineImports::default();
        wire.globals = ["left", "right"]
            .into_iter()
            .map(|name| {
                let identity = testing::identity("ParcelGraph", name);
                imports.values.insert(
                    identity.clone(),
                    ImportedValue {
                        identity: identity.clone(),
                        rep: RuntimeRep::LiftedRef,
                        entry_signature: None,
                        evaluated: true,
                        generation: 0,
                    },
                );
                GlobalDecl {
                    identity,
                    rep: RuntimeRep::LiftedRef,
                    entry_signature: None,
                    required_evaluated: true,
                    required_generation: None,
                }
            })
            .collect();
        wire.expressions.nodes[0] =
            ExprFrame::Return(vec![Atom::Ref(ValueRef::Global(GlobalId(0)))]);
        let prepared = testing::prepare(wire).unwrap();
        link_program(prepared, &imports).unwrap()
    }

    // The oracle walks authored instance adjacency, independent of heap
    // descriptors, root blocks, static catalogs, or the export traversal.
    fn reference_reachable_instances(
        edges: &[Option<(usize, usize)>],
        root: usize,
    ) -> BTreeSet<usize> {
        let mut found = BTreeSet::new();
        let mut pending = vec![root];
        while let Some(node) = pending.pop() {
            if !found.insert(node) {
                continue;
            }
            if let Some((left, right)) = edges[node] {
                pending.extend([left, right]);
            }
        }
        found
    }

    fn assert_parcel_instance_graph(
        edges: &[Option<(usize, usize)>],
        root: usize,
    ) -> BTreeSet<usize> {
        let options = PreparedMachineOptions { nursery_bytes: 128 };
        let terminal_code = Arc::new(scalar_returning_function_program());
        let (mut source, first) =
            PreparedMachine::new_shared(Arc::clone(&terminal_code), options).unwrap();
        let branch_code = Arc::new(
            source
                .compile_for_install(&parcel_binary_import_program())
                .unwrap(),
        );
        let mut programs = vec![first];
        let mut values = vec![source.retain_top(first, ValueId(0)).unwrap()];
        assert!(edges[0].is_none());
        for edge in &edges[1..] {
            let program = if let Some((left, right)) = edge {
                source
                    .install_shared(
                        Arc::clone(&branch_code),
                        [
                            (testing::identity("ParcelGraph", "left"), values[*left]),
                            (testing::identity("ParcelGraph", "right"), values[*right]),
                        ]
                        .into_iter()
                        .collect(),
                    )
                    .unwrap()
            } else {
                source
                    .install_shared(Arc::clone(&terminal_code), ImportBindings::new())
                    .unwrap()
            };
            programs.push(program);
            values.push(source.retain_top(program, ValueId(0)).unwrap());
        }
        let expected = reference_reachable_instances(edges, root);
        let parcel = source.export_parcel(values[root]).unwrap();
        let actual = programs
            .iter()
            .enumerate()
            .filter_map(|(node, program)| {
                let instance = &source.programs.attached(*program).unwrap().instance;
                parcel
                    .images()
                    .iter()
                    .any(|image| image.names_instance(instance))
                    .then_some(node)
            })
            .collect::<BTreeSet<_>>();
        assert_eq!(
            actual, expected,
            "instance adjacency: {edges:?}, root {root}"
        );
        assert_eq!(
            parcel.images().len(),
            expected.len(),
            "no duplicate manifest instances"
        );
        actual
    }

    #[test]
    fn parcel_manifest_matches_independent_reachability_with_sharing_and_edge_mutation() {
        let original = vec![None, None, None, Some((0, 0)), Some((3, 3))];
        let before = assert_parcel_instance_graph(&original, 4);
        let mut changed = original.clone();
        changed[3] = Some((0, 1));
        let after = assert_parcel_instance_graph(&changed, 4);
        assert_eq!(before, [0, 3, 4].into_iter().collect());
        assert_eq!(after, [0, 1, 3, 4].into_iter().collect());
        // A deterministic generated cohort varies diamonds, repeated edges
        // and unreachable installed instances without recompiling per node.
        for seed in 1_u64..=6 {
            let mut state = seed;
            let mut edges = vec![None, None, None];
            for node in 3..24 {
                state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
                let left = state as usize % node;
                state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
                let right = state as usize % node;
                edges.push(Some((left, right)));
            }
            assert_parcel_instance_graph(&edges, 23);
        }
    }

    #[test]
    fn a_large_shared_graph_copies_each_reachable_object_once() {
        let options = PreparedMachineOptions { nursery_bytes: 256 };
        let (mut source, _) = PreparedMachine::new(boxed_shape_program(930, 931), options).unwrap();
        let depth = 3000;
        let value = source
            .managed_builder(|mut builder| {
                let mut node = builder.constructor(DataConId(930), [])?;
                for _ in 0..depth {
                    node = builder.constructor(
                        DataConId(932),
                        [ManagedField::Borrow(&node), ManagedField::Borrow(&node)],
                    )?;
                }
                builder.finish(RealmId::ROOT, node)
            })
            .unwrap();
        let parcel = source.export_parcel(value).unwrap();
        // One Unit (16 bytes) and one Pair (24 bytes) per authored level,
        // despite exponentially many paths through the shared graph.
        assert_eq!(parcel.bytes(), 16 + depth * 24);
        assert!(parcel.bytes() > 64 * 1024);
        assert!(parcel.images().is_empty());
        let (mut destination, _) =
            PreparedMachine::new(boxed_shape_program(930, 931), options).unwrap();
        let mut value = destination
            .import_parcel(parcel, RealmId::ROOT)
            .unwrap()
            .value;
        drop(source);
        for _ in 0..depth {
            let PreparedOuter::Constructor { identity, fields } =
                destination.inspect_outer(value, RealmId::ROOT).unwrap();
            assert_eq!(identity, DataConId(932));
            let [PreparedResult::Managed(left), PreparedResult::Managed(right)] = fields.as_slice()
            else {
                panic!("pair fields")
            };
            assert_eq!(
                destination.handle_current_pointer(*left),
                destination.handle_current_pointer(*right)
            );
            assert!(destination.release(value));
            assert!(destination.release(*right));
            value = *left;
        }
        let PreparedOuter::Constructor { identity, fields } =
            destination.inspect_outer(value, RealmId::ROOT).unwrap();
        assert_eq!(identity, DataConId(930));
        assert!(fields.is_empty());
        assert!(destination.release(value));
        assert_eq!(destination.handle_count(), 0);
    }

    fn parcel_mut_var_program() -> CompiledProgram {
        use tidepool_repr::execution_schema::{OperationDecl, OperationIdentity};
        let mut wire = testing::wire_program();
        wire.signatures = vec![
            Signature {
                arguments: vec![RuntimeRep::LiftedRef],
                results: ResultContract::Returns(vec![RuntimeRep::UnliftedRef]),
            },
            Signature {
                arguments: vec![RuntimeRep::LiftedRef, RuntimeRep::Void],
                results: ResultContract::Returns(vec![RuntimeRep::UnliftedRef]),
            },
            Signature {
                arguments: vec![RuntimeRep::UnliftedRef],
                results: ResultContract::Returns(vec![RuntimeRep::LiftedRef]),
            },
            Signature {
                arguments: vec![RuntimeRep::UnliftedRef, RuntimeRep::Void],
                results: ResultContract::Returns(vec![RuntimeRep::LiftedRef]),
            },
        ];
        wire.operations = ["newMutVar#", "readMutVar#"]
            .into_iter()
            .enumerate()
            .map(|(index, name)| OperationDecl {
                identity: OperationIdentity::PrimOp(name.into()),
                signature: SignatureId((index * 2 + 1) as u32),
            })
            .collect();
        wire.expressions.nodes = [ValueId(50), ValueId(51)]
            .into_iter()
            .enumerate()
            .map(|(index, parameter)| ExprFrame::Operation {
                operation: tidepool_repr::execution_schema::OperationId(index as u32),
                arguments: vec![Atom::Ref(ValueRef::Local(parameter)), Atom::Void],
            })
            .collect();
        wire.bindings = [ValueId(50), ValueId(51)]
            .into_iter()
            .enumerate()
            .map(|(index, parameter)| {
                Group::NonRecursive(TopBinding {
                    identity: testing::identity("ParcelMutVar", &format!("entry{index}")),
                    binding: HeapBinding {
                        id: ValueId(index as u32),
                        rhs: HeapRhs::Function {
                            signature: SignatureId((index * 2) as u32),
                            parameters: vec![parameter],
                            captures: vec![],
                            body: index,
                        },
                    },
                })
            })
            .collect();
        let linked =
            link_program(testing::prepare(wire).unwrap(), &MachineImports::default()).unwrap();
        CompiledProgram::compile(&linked).unwrap()
    }

    #[test]
    fn a_native_mut_var_cycle_closes_the_image_manifest_once() {
        let options = PreparedMachineOptions { nursery_bytes: 128 };
        let code = Arc::new(parcel_mut_var_program());
        let (mut source, producer) =
            PreparedMachine::new_shared(Arc::clone(&code), options).unwrap();
        let initial = source.retain_top(producer, ValueId(1)).unwrap();
        let call = PreparedCallOptions {
            observation_budget: 100,
            collect_before_observation: true,
        };
        let result = source
            .run_entry_retained(
                producer,
                ValueId(0),
                &[PreparedInput::Managed(initial)],
                call,
                RealmId::ROOT,
            )
            .unwrap();
        let [PreparedResult::Managed(cell)] = result.values.as_slice() else {
            panic!("native MutVar#")
        };
        assert_eq!(cell.rep(), RuntimeRep::UnliftedRef);
        assert!(source.release(initial));
        let identity = testing::identity("ParcelCycle", "cell");
        let owner = install_linked(
            &mut source,
            &s3_import_consumer_program(identity.clone(), RuntimeRep::UnliftedRef, false),
            [(identity.clone(), *cell)].into_iter().collect(),
        )
        .unwrap();
        let closure = source.retain_top(owner, ValueId(0)).unwrap();
        let address =
            tidepool_heap::managed_reference::untag(source.handle_current_pointer(*cell).unwrap());
        let header = unsafe { (address as *const usize).read() };
        let descriptor = &source.descriptor_registry[&(header & !7)].descriptor;
        let payload = unsafe {
            descriptor
                .external_payload_slot(address as *mut u8, descriptor.allocation_extent() as usize)
                .unwrap()
                .read()
        };
        // The machine's authenticated store publishes the back edge. The
        // closure's image imports this cell; the cell now points to that
        // closure, closing both the physical and image dependency cycle.
        source
            .machine
            .store_external_element(
                payload,
                0,
                source.handle_current_pointer(closure).unwrap() as *mut u8,
            )
            .unwrap();
        let parcel = source.export_parcel(closure).unwrap();
        assert_eq!(parcel.images().len(), 1);
        let instance = &source.programs.attached(owner).unwrap().instance;
        assert!(parcel.images()[0].names_instance(instance));
        assert_eq!(parcel.bytes(), 16);
        let (mut destination, reader) = PreparedMachine::new_shared(code, options).unwrap();
        let caller = destination
            .install_shared(Arc::new(unlifted_parcel_program()), ImportBindings::new())
            .unwrap();
        let imported = destination.import_parcel(parcel, RealmId::ROOT).unwrap();
        drop(source);
        assert_eq!(destination.handle_count(), 1);
        let first = destination
            .run_entry_retained(
                caller,
                ValueId(2),
                &[PreparedInput::Managed(imported.value)],
                call,
                RealmId::ROOT,
            )
            .unwrap();
        let [PreparedResult::Managed(cell)] = first.values.as_slice() else {
            panic!("transferred closure returns one cell")
        };
        assert_eq!(cell.rep(), RuntimeRep::UnliftedRef);
        let read = destination
            .run_entry_retained(
                reader,
                ValueId(1),
                &[PreparedInput::Managed(*cell)],
                call,
                RealmId::ROOT,
            )
            .unwrap();
        let [PreparedResult::Managed(back)] = read.values.as_slice() else {
            panic!("lifted back edge")
        };
        assert_eq!(
            destination.handle_current_pointer(*back),
            destination.handle_current_pointer(imported.value)
        );
        let returned = destination
            .run_entry_retained(
                caller,
                ValueId(2),
                &[PreparedInput::Managed(*back)],
                call,
                RealmId::ROOT,
            )
            .unwrap();
        let [PreparedResult::Managed(returned_cell)] = returned.values.as_slice() else {
            panic!("closure returns cell")
        };
        assert_eq!(returned_cell.rep(), RuntimeRep::UnliftedRef);
        assert_eq!(
            destination.handle_current_pointer(*returned_cell),
            destination.handle_current_pointer(*cell)
        );
        assert!(destination.release(*back));
        assert!(destination.release(*returned_cell));
        assert!(destination.release(*cell));
        assert!(destination.release(imported.value));
        assert_eq!(destination.handle_count(), 0);
    }

    fn recursive_pair_program() -> CompiledProgram {
        let mut wire = testing::wire_program();
        wire.signatures[0].results = ResultContract::Returns(vec![RuntimeRep::LiftedRef]);
        wire.constructors = vec![ConstructorDecl {
            identity: tidepool_repr::execution_schema::testing::constructor_identity(
                testing::identity("ParcelCycle", "Pair"),
                testing::identity("ParcelCycle", "Pair"),
            ),
            host_id: DataConId(935),
            result_rep: RuntimeRep::LiftedRef,
            tag: 1,
            family_size: 1,
            field_reps: vec![RuntimeRep::LiftedRef, RuntimeRep::LiftedRef],
            strict_fields: vec![false, false],
            layout: CheckedLayout {
                fields: vec![
                    FieldLayout {
                        rep: RuntimeRep::LiftedRef,
                        offset: 0,
                    },
                    FieldLayout {
                        rep: RuntimeRep::LiftedRef,
                        offset: 8,
                    },
                ],
                alignment: 8,
                payload_size: 16,
                root_mask: vec![true, true],
            },
        }];
        wire.expressions.nodes = vec![
            ExprFrame::Return(vec![Atom::Ref(ValueRef::Local(ValueId(10)))]),
            ExprFrame::Let {
                bindings: Group::Recursive(vec![HeapBinding {
                    id: ValueId(10),
                    rhs: HeapRhs::Constructor {
                        constructor: ConstructorId(0),
                        fields: vec![
                            Atom::Ref(ValueRef::Local(ValueId(10))),
                            Atom::Ref(ValueRef::Local(ValueId(10))),
                        ],
                    },
                }]),
                body: 0,
            },
        ];
        let Group::NonRecursive(entry) = &mut wire.bindings[0] else {
            unreachable!()
        };
        let HeapRhs::Function { body, .. } = &mut entry.binding.rhs else {
            unreachable!()
        };
        *body = 1;
        let linked =
            link_program(testing::prepare(wire).unwrap(), &MachineImports::default()).unwrap();
        CompiledProgram::compile(&linked).unwrap()
    }

    #[test]
    fn a_recursive_native_object_graph_transfers_with_one_shared_cycle() {
        let options = PreparedMachineOptions { nursery_bytes: 128 };
        let (mut source, producer) =
            PreparedMachine::new(recursive_pair_program(), options).unwrap();
        let call = PreparedCallOptions {
            observation_budget: 100,
            collect_before_observation: true,
        };
        let result = source
            .run_entry_retained(producer, ValueId(0), &[], call, RealmId::ROOT)
            .unwrap();
        let [PreparedResult::Managed(value)] = result.values.as_slice() else {
            panic!("recursive Pair")
        };
        // Independent authored adjacency is one node with two self edges.
        assert_eq!(reference_reachable_instances(&[Some((0, 0))], 0).len(), 1);
        let parcel = source.export_parcel(*value).unwrap();
        assert_eq!(parcel.bytes(), 24);
        assert!(parcel.images().is_empty());
        let (mut destination, _) = machine();
        let arrived = destination
            .import_parcel(parcel, RealmId::ROOT)
            .unwrap()
            .value;
        drop(source);
        let token = destination.quiesce().unwrap();
        destination.collect_major(token).unwrap();
        let PreparedOuter::Constructor { identity, fields } =
            destination.inspect_outer(arrived, RealmId::ROOT).unwrap();
        assert_eq!(identity, DataConId(935));
        let [PreparedResult::Managed(left), PreparedResult::Managed(right)] = fields.as_slice()
        else {
            panic!("recursive fields")
        };
        let pointer = destination.handle_current_pointer(arrived);
        assert_eq!(destination.handle_current_pointer(*left), pointer);
        assert_eq!(destination.handle_current_pointer(*right), pointer);
        assert!(destination.release(*left));
        assert!(destination.release(*right));
        assert!(destination.release(arrived));
        assert_eq!(destination.handle_count(), 0);
    }

    #[test]
    fn a_late_copy_refusal_restores_source_headers_and_keeps_the_machine_reusable() {
        let (mut source, _) = PreparedMachine::new(
            boxed_shape_program(930, 931),
            PreparedMachineOptions { nursery_bytes: 128 },
        )
        .unwrap();
        let value = source
            .managed_builder(|mut builder| {
                let child = builder.constructor(DataConId(930), [])?;
                let pair = builder.constructor(
                    DataConId(932),
                    [ManagedField::Borrow(&child), ManagedField::Borrow(&child)],
                )?;
                builder.finish(RealmId::ROOT, pair)
            })
            .unwrap();
        let pointer = source.handle_current_pointer(value).unwrap();
        let address = tidepool_heap::managed_reference::untag(pointer);
        // Fault injection in an exclusively borrowed quiescent, exact Pair
        // allocation. Both edges name the same Unit: discovery sees the
        // valid second edge first, while the physical copier must refuse the
        // contradictory first tag after forwarding the Pair.
        let first = (address + 8) as *mut usize;
        let child = unsafe { first.read() };
        unsafe { first.write(tidepool_heap::managed_reference::untag(child) | 6) };
        let before = unsafe { std::slice::from_raw_parts(address as *const u64, 3) }.to_vec();
        let roots = source.total_persistent_roots();
        assert!(matches!(
            source.export_parcel(value),
            Err(ExecutionError::Evacuation(
                DescriptorTraceError::InvalidManagedTag { .. }
            ))
        ));
        assert_eq!(
            unsafe { std::slice::from_raw_parts(address as *const u64, 3) },
            before.as_slice()
        );
        assert_eq!(source.total_persistent_roots(), roots);
        assert_eq!(source.disposition(), MachineDisposition::Reusable);
        unsafe { first.write(child) };
        let parcel = source.export_parcel(value).unwrap();
        assert_eq!(parcel.bytes(), 40);
        let PreparedOuter::Constructor { identity, fields } =
            source.inspect_outer(value, RealmId::ROOT).unwrap();
        assert_eq!(identity, DataConId(932));
        for field in fields {
            if let PreparedResult::Managed(handle) = field {
                assert!(source.release(handle));
            }
        }
        assert!(source.release(value));
        assert_eq!(source.handle_count(), 0);
    }

    #[test]
    fn updated_borrowed_thunk_exports_only_its_settled_constructor() {
        let code = field_constructor_program(972);
        let (mut source, program) =
            PreparedMachine::from_borrowed(&code, PreparedMachineOptions { nursery_bytes: 128 })
                .unwrap();
        let thunk = source.retain_top(program, ValueId(0)).unwrap();
        let call = PreparedCallOptions {
            observation_budget: 100,
            collect_before_observation: false,
        };
        source
            .run_entry(program, ValueId(0), &[], call, RealmId::ROOT)
            .unwrap();
        let pointer = source.handle_current_pointer(thunk).unwrap();
        let address = tidepool_heap::managed_reference::untag(pointer);
        let header = unsafe { (address as *const usize).read() };
        let descriptor = &source.descriptor_registry[&(header & !7)].descriptor;
        assert_eq!(
            unsafe {
                descriptor.state(
                    address as *const u8,
                    descriptor.allocation_extent() as usize,
                )
            }
            .unwrap(),
            tidepool_heap::execution_descriptor::DescriptorState::Updated
        );
        let parcel = source.export_parcel(thunk).unwrap();
        assert!(
            parcel.images().is_empty(),
            "obsolete thunk code is not needed"
        );
        assert_eq!(parcel.constructors().len(), 1);
        let (mut destination, base) = machine();
        let value = destination
            .import_parcel(parcel, RealmId::ROOT)
            .unwrap()
            .value;
        drop(source);
        assert!(
            matches!(destination.observe_handle(base, value, 100).unwrap(), HaskellValue::Con(DataConId(972), ref fields) if fields.len() == 1)
        );
        assert!(destination.release(value));
    }

    /// Native byte-array production, an exact UnliftedRef consumer, and a
    /// dynamic caller for a transferred closure returning the byte array.
    fn unlifted_parcel_program() -> CompiledProgram {
        use tidepool_repr::execution_schema::{OperationDecl, OperationIdentity};
        let mut wire = testing::wire_program();
        wire.signatures = vec![
            Signature {
                arguments: vec![],
                results: ResultContract::Returns(vec![RuntimeRep::UnliftedRef]),
            },
            Signature {
                arguments: vec![RuntimeRep::Int(64), RuntimeRep::Void],
                results: ResultContract::Returns(vec![RuntimeRep::UnliftedRef]),
            },
            Signature {
                arguments: vec![RuntimeRep::UnliftedRef],
                results: ResultContract::Returns(vec![RuntimeRep::Int(64)]),
            },
            Signature {
                arguments: vec![RuntimeRep::LiftedRef],
                results: ResultContract::Returns(vec![RuntimeRep::UnliftedRef]),
            },
        ];
        wire.operations = vec![
            OperationDecl {
                identity: OperationIdentity::PrimOp("newByteArray#".into()),
                signature: SignatureId(1),
            },
            OperationDecl {
                identity: OperationIdentity::PrimOp("sizeofByteArray#".into()),
                signature: SignatureId(2),
            },
        ];
        wire.expressions.nodes = vec![
            ExprFrame::Operation {
                operation: tidepool_repr::execution_schema::OperationId(0),
                arguments: vec![
                    Atom::Scalar(ScalarLiteral::Int {
                        bits: 64,
                        bytes: 7_i64.to_be_bytes().to_vec(),
                    }),
                    Atom::Void,
                ],
            },
            ExprFrame::Operation {
                operation: tidepool_repr::execution_schema::OperationId(1),
                arguments: vec![Atom::Ref(ValueRef::Local(ValueId(100)))],
            },
            ExprFrame::Call {
                callee: Atom::Ref(ValueRef::Local(ValueId(101))),
                signature: SignatureId(0),
                arguments: vec![],
            },
        ];
        wire.bindings = [
            (0, 0, vec![]),
            (1, 2, vec![ValueId(100)]),
            (2, 3, vec![ValueId(101)]),
        ]
        .into_iter()
        .map(|(id, signature, parameters)| {
            Group::NonRecursive(TopBinding {
                identity: testing::identity("UnliftedParcel", &format!("entry{id}")),
                binding: HeapBinding {
                    id: ValueId(id),
                    rhs: HeapRhs::Function {
                        signature: SignatureId(signature),
                        parameters,
                        captures: vec![],
                        body: id as usize,
                    },
                },
            })
        })
        .collect();
        let prepared = testing::prepare(wire).expect("unlifted parcel program validates");
        let linked = link_program(prepared, &MachineImports::default())
            .expect("unlifted parcel program links");
        CompiledProgram::compile(&linked).expect("unlifted parcel program compiles")
    }

    #[test]
    fn transferred_unlifted_root_keeps_its_rep_and_runs_an_exact_consumer() {
        let options = PreparedMachineOptions { nursery_bytes: 64 };
        let code = Arc::new(unlifted_parcel_program());
        let (mut source, producer) =
            PreparedMachine::new_shared(Arc::clone(&code), options).expect("source");
        let (mut destination, consumer) =
            PreparedMachine::new_shared(code, options).expect("destination");
        let call = PreparedCallOptions {
            observation_budget: 100,
            collect_before_observation: true,
        };
        let produced = source
            .run_entry_retained(producer, ValueId(0), &[], call, RealmId::ROOT)
            .expect("native byte-array production");
        let [PreparedResult::Managed(original)] = produced.values.as_slice() else {
            panic!("one unlifted byte-array result");
        };
        assert_eq!(original.rep(), RuntimeRep::UnliftedRef);
        let parcel = source
            .export_parcel(*original)
            .expect("export unlifted root");
        let arrived = destination
            .import_parcel(parcel, RealmId::ROOT)
            .expect("import unlifted root")
            .value;
        assert_eq!(arrived.rep(), RuntimeRep::UnliftedRef);
        // Native consumption and collection continue after the source owners drop.
        drop(source);
        destination.pin(consumer).unwrap();
        destination
            .collect_major(destination.quiesce().unwrap())
            .unwrap();
        assert_eq!(destination.machine.external_storage_stats().live_objects, 1);
        let consumed = destination
            .run_entry_retained(
                consumer,
                ValueId(1),
                &[PreparedInput::Managed(arrived)],
                call,
                RealmId::ROOT,
            )
            .expect("exact UnliftedRef consumer accepts the transferred value");
        assert_eq!(consumed.values, vec![PreparedResult::Scalar(7)]);
        assert!(destination.release(arrived));
        destination
            .collect_major(destination.quiesce().unwrap())
            .unwrap();
        assert_eq!(destination.machine.external_storage_stats().live_objects, 0);
    }

    #[test]
    fn transferred_closure_keeps_its_unlifted_import_rep_and_runs() {
        let options = PreparedMachineOptions { nursery_bytes: 64 };
        let code = Arc::new(unlifted_parcel_program());
        let (mut source, producer) =
            PreparedMachine::new_shared(Arc::clone(&code), options).expect("source");
        let (mut destination, consumer) =
            PreparedMachine::new_shared(code, options).expect("destination");
        let call = PreparedCallOptions {
            observation_budget: 100,
            collect_before_observation: true,
        };
        let produced = source
            .run_entry_retained(producer, ValueId(0), &[], call, RealmId::ROOT)
            .expect("native byte-array production");
        let [PreparedResult::Managed(original)] = produced.values.as_slice() else {
            panic!("one unlifted byte-array result");
        };
        let identity = testing::identity("UnliftedParcel", "importedArray");
        let imports = [(identity.clone(), *original)].into_iter().collect();
        let closure_program = install_linked(
            &mut source,
            &s3_import_consumer_program(identity.clone(), RuntimeRep::UnliftedRef, false),
            imports,
        )
        .expect("closure imports the native unlifted value");
        let closure = source
            .retain_top(closure_program, ValueId(0))
            .expect("retain closure");
        let parcel = source
            .export_parcel(closure)
            .expect("export closure and import root");
        let imported = destination
            .import_parcel(parcel, RealmId::ROOT)
            .expect("receiver installs the closure with its UnliftedRef import");
        assert_eq!(imported.value.rep(), RuntimeRep::LiftedRef);
        assert_eq!(destination.handle_count(), 1);
        drop(source);
        let returned = destination
            .run_entry_retained(
                consumer,
                ValueId(2),
                &[PreparedInput::Managed(imported.value)],
                call,
                RealmId::ROOT,
            )
            .expect("transferred closure returns its unlifted import");
        let [PreparedResult::Managed(array)] = returned.values.as_slice() else {
            panic!("closure returns one byte array");
        };
        assert_eq!(array.rep(), RuntimeRep::UnliftedRef);
        let consumed = destination
            .run_entry_retained(
                consumer,
                ValueId(1),
                &[PreparedInput::Managed(*array)],
                call,
                RealmId::ROOT,
            )
            .expect("exact UnliftedRef consumer reads the closure's result");
        assert_eq!(consumed.values, vec![PreparedResult::Scalar(7)]);
        assert!(destination.release(*array));
        assert!(destination.release(imported.value));
    }

    /// A value whose code lives in an image the receiver never installed:
    /// the parcel names the image, the receiver installs it, and the value
    /// runs there. The image (`direct_import_caller`) imports another
    /// machine's unforced CAF (`thunk_to_closure`), so the parcel also
    /// carries that import's current value; the receiver's install binds
    /// the copy and forcing happens on the receiver, with the sender's
    /// snapshot of the binding.
    #[test]
    fn a_closure_over_an_imported_binding_runs_on_a_machine_that_never_installed_its_image() {
        let options = PreparedMachineOptions {
            nursery_bytes: RunOptions::default().nursery_bytes,
        };
        let (mut left, producer) =
            PreparedMachine::new(thunk_to_closure_program(), options).expect("left installs A");
        let caf = left
            .retain_top(producer, ValueId(0))
            .expect("A's unforced CAF is retained without running it");
        let mut imports = ImportBindings::new();
        imports.insert(thunk_to_closure_identity(), caf);
        let caller = install_linked(
            &mut left,
            &direct_import_caller_program(thunk_to_closure_identity()),
            imports,
        )
        .expect("C installs on the left, importing A's CAF");
        let entry = left
            .retain_top(caller, ValueId(0))
            .expect("C's entry function is retained");

        let parcel = left.export_parcel(entry).expect("export");
        assert_eq!(
            parcel.images().len(),
            2,
            "the parcel names C (the static function's image) and A (the CAF's image)"
        );
        assert!(
            parcel.images().iter().any(|image| image.imports.len() == 1),
            "C's one import slot travels as an extra root"
        );

        let (mut right, _base) = PreparedMachine::new(
            CompiledProgram::compile(&base_program(958)).expect("base"),
            options,
        )
        .expect("right installs an unrelated base image");
        let before = right.residency().programs;
        assert_eq!(right.handle_count(), 0);
        let original = Arc::clone(&left.programs.attached(caller).unwrap().instance);
        let crate::prepared_program::ImportedParcel { value: arrived, .. } = right
            .import_parcel(parcel, RealmId::ROOT)
            .expect("right imports, installing both images");
        assert_eq!(
            right.handle_count(),
            1,
            "dependency slots must not publish independent handles"
        );
        let [Some(installed)] = right.match_instances([&original].into_iter()).unwrap()[..] else {
            panic!("the exact caller crossed the boundary")
        };
        let received = right.programs.attached(installed).unwrap().program.get();
        let imported = received.managed_imports().next().unwrap();
        assert_eq!(imported.identity, thunk_to_closure_identity());
        assert_eq!(right.residency().programs, before + 2);
        let repeated = left
            .export_parcel(entry)
            .expect("export the same instances again");
        let crate::prepared_program::ImportedParcel {
            value: repeated_value,
            ..
        } = right
            .import_parcel(repeated, RealmId::ROOT)
            .expect("already installed instances retain their bindings");
        assert_eq!(right.handle_count(), 2);
        assert_eq!(
            right.match_instances([&original].into_iter()).unwrap(),
            [Some(installed)]
        );
        assert_eq!(right.residency().programs, before + 2);
        assert!(right.release(repeated_value));
        // Call the imported entry through a caller that takes a closure.
        let call_site =
            install_linked(&mut right, &closure_caller_program(), ImportBindings::new())
                .expect("right installs a caller");
        let call = PreparedCallOptions {
            observation_budget: RunOptions::default().observation_budget,
            collect_before_observation: true,
        };
        let called = right
            .run_entry_retained(
                call_site,
                ValueId(0),
                &[PreparedInput::Managed(arrived)],
                call,
                RealmId::ROOT,
            )
            .expect("the imported entry runs on the right, forcing its imported CAF there");
        let [PreparedResult::Managed(result)] = called.values.as_slice() else {
            panic!("one managed result");
        };
        let PreparedOuter::Constructor { identity, .. } = right
            .inspect_outer(*result, RealmId::ROOT)
            .expect("the closure's captured constructor inspects");
        assert_eq!(identity, tidepool_repr::DataConId(1_301));
        assert_eq!(right.disposition(), MachineDisposition::Reusable);
        // The left machine never forced its CAF and still can.
        let left_called = left
            .run_entry_retained(caller, ValueId(0), &[], call, RealmId::ROOT)
            .expect("the left machine is untouched by the export");
        assert_eq!(left_called.values.len(), 1);
        assert!(right.release(*result));
        assert!(right.release(arrived));
    }

    #[test]
    fn cancelled_parcel_install_preserves_the_receiving_machine() {
        let options = PreparedMachineOptions {
            nursery_bytes: RunOptions::default().nursery_bytes,
        };
        let (mut source, producer) =
            PreparedMachine::new(managed_roundtrip_program(), options).unwrap();
        let function = source.retain_top(producer, ValueId(1)).unwrap();
        let parcel = source.export_parcel(function).unwrap();
        assert_eq!(parcel.images().len(), 1);
        let (mut receiver, base) = PreparedMachine::new(
            CompiledProgram::compile(&base_program(7_959)).unwrap(),
            options,
        )
        .unwrap();
        let before = receiver.residency();
        receiver.set_invocation_cancel(Some(Arc::new(std::sync::atomic::AtomicBool::new(true))));
        let result = receiver.import_parcel(parcel, RealmId::ROOT);
        receiver.set_invocation_cancel(None);
        assert_eq!(receiver.disposition(), MachineDisposition::Reusable);
        assert!(
            matches!(result, Err(ExecutionError::Runtime(failure)) if failure.cause == RuntimeError::Cancelled)
        );
        assert_eq!(receiver.residency(), before);
        receiver
            .run_entry(
                base,
                ValueId(0),
                &[],
                PreparedCallOptions {
                    observation_budget: RunOptions::default().observation_budget,
                    collect_before_observation: false,
                },
                RealmId::ROOT,
            )
            .expect("existing entry remains callable");
        receiver
            .import_parcel(source.export_parcel(function).unwrap(), RealmId::ROOT)
            .expect("a later import succeeds with the original parcel image");
    }

    fn retained_array(
        options: PreparedMachineOptions,
    ) -> (PreparedMachine<'static>, PreparedHandle) {
        let (mut source, producer) = PreparedMachine::new(
            super::super::retention_tests::boxed_array_program(),
            options,
        )
        .unwrap();
        let batch = source
            .run_entry_retained(
                producer,
                ValueId(0),
                &[],
                PreparedCallOptions {
                    observation_budget: 0,
                    collect_before_observation: false,
                },
                RealmId::ROOT,
            )
            .unwrap();
        let [PreparedResult::Managed(root)] = batch.values.as_slice() else {
            panic!("fixture must return a boxed array");
        };
        (source, *root)
    }

    #[test]
    fn refused_parcel_discards_copied_arrays_and_their_remembered_slots() {
        let options = PreparedMachineOptions {
            nursery_bytes: RunOptions::default().nursery_bytes,
        };
        let (mut source, root) = retained_array(options);
        let parcel = source.export_parcel(root).unwrap();
        assert!(!parcel.images().is_empty());
        let (mut receiver, base) = PreparedMachine::new(
            CompiledProgram::compile(&base_program(7_959)).unwrap(),
            options,
        )
        .unwrap();
        let before = receiver.residency();
        let ledger = receiver.machine.external_storage_stats();
        let remembered = receiver.machine.remembered_slots_count();
        let arenas = receiver.machine.old_space_arena_ranges();
        receiver.fail_catalog_after_stage = true;
        let refused = receiver.import_parcel(parcel, RealmId::ROOT);
        receiver.fail_catalog_after_stage = false;
        assert!(
            matches!(
                refused,
                Err(ExecutionError::Invariant("injected static catalog failure"))
            ),
            "unexpected result: {:?}",
            refused.err()
        );
        let after = receiver.machine.external_storage_stats();
        assert_eq!(
            after.allocated_objects,
            ledger.allocated_objects + 1,
            "reach post-copy failure"
        );
        assert_eq!(
            (
                after.live_objects,
                after.live_bytes,
                receiver.machine.remembered_slots_count()
            ),
            (ledger.live_objects, ledger.live_bytes, remembered)
        );
        assert_eq!(receiver.machine.old_space_arena_ranges(), arenas);
        assert_eq!(receiver.residency(), before);
        receiver.pin(base).unwrap();
        receiver.collect_major(receiver.quiesce().unwrap()).unwrap();
        let retried = receiver
            .import_parcel(source.export_parcel(root).unwrap(), RealmId::ROOT)
            .unwrap();
        assert_eq!(
            receiver.machine.external_storage_stats().live_objects,
            ledger.live_objects + 1
        );
        assert_eq!(receiver.machine.remembered_slots_count(), remembered + 1);
        assert!(receiver.release(retried.value));
    }

    #[test]
    fn released_parcel_reclaims_only_its_copied_arrays_and_remembered_slots() {
        let options = PreparedMachineOptions {
            nursery_bytes: RunOptions::default().nursery_bytes,
        };
        let (mut source, root) = retained_array(options);
        let (mut receiver, base) = PreparedMachine::new(
            CompiledProgram::compile(&base_program(7_959)).unwrap(),
            options,
        )
        .unwrap();
        receiver.pin(base).unwrap();
        let live = |machine: &PreparedMachine<'_>| {
            let ledger = machine.machine.external_storage_stats();
            (
                ledger.live_objects,
                ledger.live_bytes,
                machine.machine.remembered_slots_count(),
            )
        };
        let empty = live(&receiver);
        let first = receiver
            .import_parcel(source.export_parcel(root).unwrap(), RealmId::ROOT)
            .unwrap();
        let one = live(&receiver);
        assert_eq!(one.0, empty.0 + 1);
        assert_eq!(one.2, empty.2 + 1);
        let second = receiver
            .import_parcel(source.export_parcel(root).unwrap(), RealmId::ROOT)
            .unwrap();
        assert_eq!(live(&receiver).0, empty.0 + 2);
        assert!(source.release(root));
        source.collect_major(source.quiesce().unwrap()).unwrap();
        assert_eq!(live(&source), (0, 0, 0), "original promoted array");
        assert!(receiver.release(first.value));
        receiver.collect_major(receiver.quiesce().unwrap()).unwrap();
        assert_eq!(live(&receiver), one, "the other copy still has a handle");
        receiver
            .export_parcel(second.value)
            .expect("survivor is still readable");
        assert!(receiver.release(second.value));
        receiver.collect_major(receiver.quiesce().unwrap()).unwrap();
        assert_eq!(live(&receiver), empty, "no wrapper still owns this array");
    }

    fn rejected_parcel_restores_receiver(refuse_staged: bool, copied_heap: bool) {
        let options = PreparedMachineOptions {
            nursery_bytes: RunOptions::default().nursery_bytes,
        };
        let (mut source, producer) =
            PreparedMachine::new(managed_roundtrip_program(), options).expect("source installs A");
        let source_function = source
            .retain_top(producer, ValueId(1))
            .expect("source static function");
        let identity = testing::identity("ParcelRollback", "function");
        let mut bindings = ImportBindings::new();
        bindings.insert(identity.clone(), source_function);
        let caller = install_linked(
            &mut source,
            &direct_import_caller_program_with_heap_top(identity, true),
            bindings,
        )
        .expect("source installs C importing A");
        let entry = source.retain_top(caller, ValueId(0)).expect("source entry");
        let root = if copied_heap {
            source
                .managed_builder(|mut builder| {
                    let wrapper =
                        builder.constructor(DataConId(7_960), [ManagedField::Handle(entry)])?;
                    builder.finish(RealmId::ROOT, wrapper)
                })
                .expect("copied root")
        } else {
            entry
        };
        let mut parcel = source
            .export_parcel(root)
            .expect("export dependency closure");
        let constructor_ids = parcel
            .constructors()
            .iter()
            .map(|entry| entry.declaration.host_id)
            .chain(parcel.images().iter().flat_map(|entry| {
                entry
                    .image
                    .interned_constructors
                    .iter()
                    .map(|(declaration, _)| declaration.host_id)
            }))
            .collect::<Vec<_>>();
        assert_eq!(parcel.bytes() > 0, copied_heap);
        assert_eq!(parcel.images().len(), 2);
        if !refuse_staged {
            parcel.images_mut()[0].imports.end = usize::MAX;
        }

        let (mut receiver, base) = PreparedMachine::new(
            CompiledProgram::compile(&base_program(7_959)).expect("base"),
            options,
        )
        .expect("receiver base");
        let before = receiver.residency();
        for identity in &constructor_ids {
            assert!(receiver.interner.by_host(*identity).is_none());
        }
        let cells_before = receiver.machine.root_cell_allocation_counts();
        receiver.fail_catalog_after_stage = refuse_staged;
        let refused = receiver.import_parcel(parcel, RealmId::ROOT);
        receiver.fail_catalog_after_stage = false;
        assert!(matches!(refused, Err(ExecutionError::Invariant(reason))
        if reason == if refuse_staged {
            "injected static catalog failure"
        } else {
            "import_parcel: an image import names a root the parcel lacks"
        }));

        assert_eq!(
            receiver.residency(),
            before,
            "failed parcel leaves no roots, images, or descriptors"
        );
        for identity in &constructor_ids {
            assert!(
                receiver.interner.by_host(*identity).is_none(),
                "failed parcel must not retain constructor authority"
            );
        }
        let cells_after = receiver.machine.root_cell_allocation_counts();
        assert_eq!(receiver.machine.rust_roots_len(), 0);
        assert_eq!(
            cells_after,
            (cells_before.0, cells_before.1 + u64::from(refuse_staged)),
            "only a staged copy allocates a result cell; refusal releases it"
        );
        assert!(
            !receiver.unpin(base),
            "rollback must not pin unrelated programs"
        );
        receiver
            .pin(base)
            .expect("keep baseline through collection");
        let receipt = receiver
            .collect_major(receiver.quiesce().expect("quiescent after rollback"))
            .expect("post-failure collection sees no abandoned heap top");
        assert!(receipt.programs.is_empty());
        receiver
            .run_entry(
                base,
                ValueId(0),
                &[],
                PreparedCallOptions {
                    observation_budget: RunOptions::default().observation_budget,
                    collect_before_observation: false,
                },
                RealmId::ROOT,
            )
            .expect("receiver remains runnable after rollback");
    }

    #[test]
    fn a_rejected_static_parcel_before_first_install_releases_its_dependencies() {
        rejected_parcel_restores_receiver(false, false);
    }

    #[test]
    fn a_rejected_static_parcel_after_staging_rolls_back_all_dependencies() {
        rejected_parcel_restores_receiver(true, false);
    }

    #[test]
    fn a_rejected_copied_parcel_before_first_install_releases_its_dependencies() {
        rejected_parcel_restores_receiver(false, true);
    }

    #[test]
    fn a_rejected_copied_parcel_after_staging_rolls_back_all_dependencies() {
        rejected_parcel_restores_receiver(true, true);
    }

    #[test]
    fn refused_parcel_preserves_an_existing_native_root_and_allows_retry() {
        let options = PreparedMachineOptions {
            nursery_bytes: RunOptions::default().nursery_bytes,
        };
        let (mut source, producer) =
            PreparedMachine::new(managed_roundtrip_program(), options).expect("source");
        let root = source
            .retain_top(producer, ValueId(0))
            .expect("transferable root");
        let (mut receiver, program) = PreparedMachine::new(
            CompiledProgram::compile(&base_program(7_959)).expect("native image"),
            options,
        )
        .expect("receiver");
        let retained = receiver
            .retain_top(program, ValueId(0))
            .expect("actual native root");
        let before = receiver.residency();
        receiver.fail_catalog_after_stage = true;
        let rejected = receiver.import_parcel(source.export_parcel(root).unwrap(), RealmId::ROOT);
        receiver.fail_catalog_after_stage = false;
        assert!(matches!(
            rejected,
            Err(ExecutionError::Invariant("injected static catalog failure"))
        ));
        assert_eq!(receiver.residency(), before);
        assert_eq!(receiver.handle_count(), 1);
        let receipt = receiver.collect_major(receiver.quiesce().unwrap()).unwrap();
        assert!(receipt.programs.is_empty());
        receiver
            .run_entry(
                program,
                ValueId(0),
                &[],
                PreparedCallOptions {
                    observation_budget: RunOptions::default().observation_budget,
                    collect_before_observation: false,
                },
                RealmId::ROOT,
            )
            .expect("pre-existing entry remains callable");
        let imported = receiver
            .import_parcel(source.export_parcel(root).unwrap(), RealmId::ROOT)
            .unwrap();
        assert_eq!(imported.programs.len(), 1);
        assert!(receiver.release(imported.value));
        assert!(receiver.release(retained));
    }

    fn p7_case_producer_identity() -> SymbolIdentity {
        testing::identity("P7Case", "producer")
    }

    fn p7_case_family_identity() -> tidepool_repr::execution_schema::TypeIdentity {
        tidepool_repr::execution_schema::testing::type_identity(testing::identity(
            "P7Case", "Family",
        ))
    }

    /// A's two declared constructors for the algebraic-case parcel test:
    /// one family, `First` (nullary) and `Second` (one lifted field).
    fn p7_case_constructor_decls() -> Vec<ConstructorDecl> {
        vec![
            ConstructorDecl {
                identity: tidepool_repr::execution_schema::testing::constructor_identity(
                    testing::identity("P7Case", "First"),
                    testing::identity("P7Case", "Family"),
                ),
                host_id: tidepool_repr::DataConId(7_801),
                result_rep: RuntimeRep::LiftedRef,
                tag: 1,
                family_size: 2,
                field_reps: vec![],
                strict_fields: vec![],
                layout: CheckedLayout {
                    fields: vec![],
                    alignment: 1,
                    payload_size: 0,
                    root_mask: vec![],
                },
            },
            ConstructorDecl {
                identity: tidepool_repr::execution_schema::testing::constructor_identity(
                    testing::identity("P7Case", "Second"),
                    testing::identity("P7Case", "Family"),
                ),
                host_id: tidepool_repr::DataConId(7_802),
                result_rep: RuntimeRep::LiftedRef,
                tag: 2,
                family_size: 2,
                field_reps: vec![RuntimeRep::LiftedRef],
                strict_fields: vec![true],
                layout: CheckedLayout {
                    fields: vec![FieldLayout {
                        rep: RuntimeRep::LiftedRef,
                        offset: 0,
                    }],
                    alignment: 8,
                    payload_size: 8,
                    root_mask: vec![true],
                },
            },
        ]
    }

    /// A for the algebraic-case parcel test: a memoized CAF whose forced
    /// value is `Second(marker)` -- the family's SECOND constructor,
    /// carrying one lifted field (a nullary `P7Marker.Tag`) -- so the
    /// value crossing to another machine is an evaluated constructor, not
    /// a thunk.
    fn p7_case_producer_program() -> CompiledProgram {
        let mut wire = testing::wire_program();
        wire.signatures[0].results = ResultContract::Returns(vec![RuntimeRep::LiftedRef]);
        wire.constructors.extend(p7_case_constructor_decls());
        wire.constructors.push(ConstructorDecl {
            identity: tidepool_repr::execution_schema::testing::constructor_identity(
                testing::identity("P7Marker", "Tag"),
                testing::identity("P7Marker", "Tag"),
            ),
            host_id: tidepool_repr::DataConId(7_803),
            result_rep: RuntimeRep::LiftedRef,
            tag: 1,
            family_size: 1,
            field_reps: vec![],
            strict_fields: vec![],
            layout: CheckedLayout {
                fields: vec![],
                alignment: 1,
                payload_size: 0,
                root_mask: vec![],
            },
        });
        wire.expressions.nodes = vec![
            // 0: Second(marker)
            ExprFrame::Construct {
                constructor: ConstructorId(1),
                fields: vec![Atom::Ref(ValueRef::Local(ValueId(50)))],
            },
            // 1: let marker = P7Marker.Tag in node 0
            ExprFrame::Let {
                bindings: Group::NonRecursive(HeapBinding {
                    id: ValueId(50),
                    rhs: HeapRhs::Constructor {
                        constructor: ConstructorId(2),
                        fields: vec![],
                    },
                }),
                body: 0,
            },
        ];
        let Group::NonRecursive(top) = &mut wire.bindings[0] else {
            unreachable!()
        };
        top.identity = p7_case_producer_identity();
        top.binding.rhs = HeapRhs::Thunk {
            signature: SignatureId(0),
            update: UpdatePolicy::Memoize,
            captures: vec![],
            body: 1,
        };
        let prepared = testing::prepare(wire).expect("p7 case producer fixture");
        let linked = link_program(prepared, &MachineImports::default())
            .expect("p7 case producer fixture links");
        CompiledProgram::compile(&linked).expect("p7 case producer fixture compiles")
    }

    /// B for the algebraic-case parcel test: a zero-argument entry that
    /// imports A's top (`required_evaluated: true`) and cases on it,
    /// declaring its own copies of A's two constructors so its generated
    /// `Case` dispatch matches A's cell through the shared, interned
    /// descriptor (the `x1_generated_case_reads_a_foreign_constructor...`
    /// pattern). Each alternative returns a distinct, freshly built
    /// constructor so the branch actually taken is observable.
    fn p7_case_consumer_program(
        identity: SymbolIdentity,
    ) -> tidepool_repr::execution_schema::LinkedProgram {
        let mut wire = testing::wire_program();
        wire.signatures[0] = Signature {
            arguments: vec![],
            results: ResultContract::Returns(vec![RuntimeRep::LiftedRef]),
        };
        wire.globals = vec![GlobalDecl {
            identity: identity.clone(),
            rep: RuntimeRep::LiftedRef,
            entry_signature: None,
            required_evaluated: true,
            required_generation: None,
        }];
        wire.constructors.extend(p7_case_constructor_decls());
        wire.constructors.push(ConstructorDecl {
            identity: tidepool_repr::execution_schema::testing::constructor_identity(
                testing::identity("P7CaseResult", "SawFirst"),
                testing::identity("P7CaseResult", "Family"),
            ),
            host_id: tidepool_repr::DataConId(7_811),
            result_rep: RuntimeRep::LiftedRef,
            tag: 1,
            family_size: 2,
            field_reps: vec![],
            strict_fields: vec![],
            layout: CheckedLayout {
                fields: vec![],
                alignment: 1,
                payload_size: 0,
                root_mask: vec![],
            },
        });
        wire.constructors.push(ConstructorDecl {
            identity: tidepool_repr::execution_schema::testing::constructor_identity(
                testing::identity("P7CaseResult", "SawSecond"),
                testing::identity("P7CaseResult", "Family"),
            ),
            host_id: tidepool_repr::DataConId(7_812),
            result_rep: RuntimeRep::LiftedRef,
            tag: 2,
            family_size: 2,
            field_reps: vec![],
            strict_fields: vec![],
            layout: CheckedLayout {
                fields: vec![],
                alignment: 1,
                payload_size: 0,
                root_mask: vec![],
            },
        });
        wire.expressions.nodes = vec![
            // 0: the scrutinee: A's imported top.
            ExprFrame::Return(vec![Atom::Ref(ValueRef::Global(GlobalId(0)))]),
            // 1: First branch -> SawFirst.
            ExprFrame::Construct {
                constructor: ConstructorId(2),
                fields: vec![],
            },
            // 2: Second branch -> SawSecond.
            ExprFrame::Construct {
                constructor: ConstructorId(3),
                fields: vec![],
            },
            // 3: the algebraic Case itself.
            ExprFrame::Case {
                scrutinee: 0,
                binder: ValueId(49),
                scrutinee_results: ResultContract::Returns(vec![RuntimeRep::LiftedRef]),
                kind: CaseKind::Algebraic(p7_case_family_identity()),
                alternatives: vec![
                    Alternative {
                        pattern: AlternativePattern::Constructor(ConstructorId(0)),
                        binders: vec![],
                        body: 1,
                    },
                    Alternative {
                        pattern: AlternativePattern::Constructor(ConstructorId(1)),
                        binders: vec![ValueId(50)],
                        body: 2,
                    },
                ],
            },
        ];
        let Group::NonRecursive(top) = &mut wire.bindings[0] else {
            unreachable!()
        };
        top.binding.rhs = HeapRhs::Function {
            signature: SignatureId(0),
            parameters: vec![],
            captures: vec![],
            body: 3,
        };
        let prepared = testing::prepare(wire).expect("p7 case consumer fixture");
        let mut imports = MachineImports::default();
        imports.values.insert(
            identity.clone(),
            ImportedValue {
                identity,
                rep: RuntimeRep::LiftedRef,
                entry_signature: None,
                evaluated: true,
                generation: 0,
            },
        );
        link_program(prepared, &imports).expect("p7 case consumer fixture links")
    }

    /// A machine that never installed B's (or A's) image still runs a
    /// generated algebraic `Case` over an imported EVALUATED constructor
    /// correctly: the parcel carries A's interned constructor descriptors
    /// alongside the images, and B's `Case` dispatch, compiled on `left`
    /// against those same descriptors, recognises the imported cell's
    /// second-constructor shape on `right` too.
    #[test]
    fn an_evaluated_constructor_import_is_cased_on_a_machine_that_never_installed_its_image() {
        let options = PreparedMachineOptions {
            nursery_bytes: RunOptions::default().nursery_bytes,
        };
        let (mut left, producer) =
            PreparedMachine::new(p7_case_producer_program(), options).expect("left installs A");
        let call = PreparedCallOptions {
            observation_budget: RunOptions::default().observation_budget,
            collect_before_observation: false,
        };
        left.run_entry(producer, ValueId(0), &[], call, RealmId::ROOT)
            .expect("A's CAF forces to Second(marker)");
        let producer_handle = left
            .retain_top(producer, ValueId(0))
            .expect("A's evaluated top is retained");
        let mut imports = ImportBindings::new();
        imports.insert(p7_case_producer_identity(), producer_handle);
        let consumer = install_linked(
            &mut left,
            &p7_case_consumer_program(p7_case_producer_identity()),
            imports,
        )
        .expect("B installs on the left, importing A's evaluated Second and declaring A's constructors identically");
        let entry = left
            .retain_top(consumer, ValueId(0))
            .expect("B's entry is retained");

        let parcel = left.export_parcel(entry).expect("export");
        // The exported value is B's static entry closing over an already
        // EVALUATED import: no owned (callable) header from A crosses --
        // A's whole contribution is its two interned, ownerless constructor
        // descriptors, carried directly as `ParcelConstructor`s rather than
        // by naming A's image. Only B, whose static code the receiver must
        // actually run, is named.
        assert_eq!(
            parcel.images().len(),
            1,
            "only B's image is named; A contributes no owned header, only interned constructors"
        );
        assert!(
            parcel.images().iter().any(|image| Arc::ptr_eq(
                &image.image,
                &left
                    .programs
                    .attached(consumer)
                    .unwrap()
                    .program
                    .shared()
                    .unwrap()
            )),
            "the parcel names B's image"
        );
        assert!(
            parcel
                .constructors()
                .iter()
                .any(|constructor| constructor.declaration.host_id
                    == tidepool_repr::DataConId(7_802)),
            "the parcel carries A's Second constructor descriptor: {:?}",
            parcel
                .constructors()
                .iter()
                .map(|constructor| constructor.declaration.host_id)
                .collect::<Vec<_>>()
        );

        let (mut right, right_base) = PreparedMachine::new(
            CompiledProgram::compile(&base_program(7_890)).expect("base"),
            options,
        )
        .expect("right installs an unrelated base image, lacking both A and B");
        let crate::prepared_program::ImportedParcel { value: arrived, .. } = right
            .import_parcel(parcel, RealmId::ROOT)
            .expect("right imports, installing both A and B");
        let call_site =
            install_linked(&mut right, &closure_caller_program(), ImportBindings::new())
                .expect("right installs a caller over the imported zero-argument entry");
        let called = right
            .run_entry_retained(
                call_site,
                ValueId(0),
                &[PreparedInput::Managed(arrived)],
                call,
                RealmId::ROOT,
            )
            .expect(
                "B's generated Case recognises A's imported Second cell through the carried \
                 descriptor, on a machine that never installed either image",
            );
        let [PreparedResult::Managed(result)] = called.values.as_slice() else {
            panic!("one managed result");
        };
        let PreparedOuter::Constructor { identity, .. } = right
            .inspect_outer(*result, RealmId::ROOT)
            .expect("the Case's result inspects");
        assert_eq!(
            identity,
            tidepool_repr::DataConId(7_812),
            "the Second alternative fired, not the First one or a case miss"
        );
        let _ = right_base;
        assert!(right.release(*result));
        assert!(right.release(arrived));
    }

    /// An imported evaluated constructor's field survives the parcel, and
    /// the exporting machine, being dropped entirely: `import_parcel`
    /// installs a copy of the source image bound by its own `Arc`, so the
    /// receiver becomes the sole owner once the sender is gone.
    #[test]
    fn an_imported_constructor_outlives_its_parcel_and_its_source_machine() {
        let options = PreparedMachineOptions {
            nursery_bytes: RunOptions::default().nursery_bytes,
        };
        let (mut left, left_id) =
            PreparedMachine::new(field_constructor_program(972), options).expect("left installs A");
        let call = PreparedCallOptions {
            observation_budget: RunOptions::default().observation_budget,
            collect_before_observation: false,
        };
        left.run_entry(left_id, ValueId(0), &[], call, RealmId::ROOT)
            .expect("left evaluates its top");
        let handle = left
            .retain_top(left_id, ValueId(0))
            .expect("left retains the evaluated top");
        let budget = RunOptions::default().observation_budget;
        let before = left
            .observe_handle(left_id, handle, budget)
            .expect("left observes the value before export");
        assert!(matches!(
            before,
            tidepool_bridge::HaskellValue::Con(id, ref fields)
                if id == tidepool_repr::DataConId(972) && fields.len() == 1
        ));

        let parcel = left.export_parcel(handle).expect("export");
        assert!(
            parcel.bytes() > 0,
            "a heap constructor is copied, not shared"
        );

        let (mut right, right_base) = PreparedMachine::new(
            CompiledProgram::compile(&base_program(7_891)).expect("base"),
            options,
        )
        .expect("right installs an unrelated base image, lacking A's");
        let crate::prepared_program::ImportedParcel { value: arrived, .. } = right
            .import_parcel(parcel, RealmId::ROOT)
            .expect("right imports, installing A's image it lacked");
        // The parcel is consumed by `import_parcel`; the source machine is
        // dropped entirely, leaving `right` the sole owner of the imported
        // image and value.
        drop(left);

        let collect = PreparedCallOptions {
            collect_before_observation: true,
            ..call
        };
        right
            .run_entry(right_base, ValueId(0), &[], collect, RealmId::ROOT)
            .expect("a forced collection on the receiver, now the only owner of A's image");
        let rendered = |value: &tidepool_bridge::HaskellValue| format!("{value:?}");
        assert_eq!(
            rendered(
                &right
                    .observe_handle(right_base, arrived, budget)
                    .expect("the imported value's field is intact after its source is gone")
            ),
            rendered(&before)
        );
        assert!(right.release(arrived));
    }

    #[test]
    fn export_refuses_borrowed_code_whose_instance_cannot_be_retained() {
        // A constructor's descriptor is no longer the right fixture here:
        // constructors now travel in the parcel as `ParcelConstructor`
        // (unowned by design -- an image that declares one shares the
        // process-wide descriptor), so importing one is legitimately valid
        // regardless of whether the image itself installs. An unforced
        // CAF's header, by contrast, is owned by its compiled image alone
        // and never travels except by that image installing -- and a
        // BORROWED install (no `Arc<CompiledProgram>` behind it) cannot
        // furnish the parcel a code owner, so export refuses it.
        let compiled = thunk_to_closure_program();
        let options = PreparedMachineOptions {
            nursery_bytes: RunOptions::default().nursery_bytes,
        };
        let (mut left, left_id) = PreparedMachine::from_borrowed(&compiled, options).expect("left");
        let handle = left
            .retain_top(left_id, ValueId(0))
            .expect("left retains its unforced CAF, never running it");
        assert!(matches!(
            left.export_parcel(handle),
            Err(ExecutionError::BorrowedParcelCode)
        ));
        assert_eq!(
            left.handle_count(),
            1,
            "a refused export keeps its source handle"
        );
        assert!(left.release(handle));
        assert_eq!(left.disposition(), MachineDisposition::Reusable);
    }

    #[test]
    fn one_image_shared_by_arc_installs_on_four_machines_each_on_its_own_thread() {
        // Parcel 3: one `Arc<CompiledProgram>` -- minted on this (the main)
        // thread -- installed on four machines, each created and run
        // entirely on its own thread. `CompiledProgram: Send + Sync`
        // (its own `unsafe impl`, `prepared_program.rs`) is what makes
        // moving the `Arc` into each thread sound; each machine still lives
        // and runs only on the thread that created it. Exactly one of the
        // four machines pays for the codegen this image already did --
        // whichever install call gets there first (see
        // `CompiledProgram::charge_codegen_once`).
        let compiled =
            Arc::new(CompiledProgram::compile(&base_program(953)).expect("image compiles"));
        let options = PreparedMachineOptions {
            nursery_bytes: RunOptions::default().nursery_bytes,
        };
        let call = PreparedCallOptions {
            observation_budget: RunOptions::default().observation_budget,
            collect_before_observation: true,
        };
        let charged_functions: Vec<u64> = std::thread::scope(|scope| {
            let workers: Vec<_> = (0..4)
                .map(|_| {
                    let image = Arc::clone(&compiled);
                    scope.spawn(move || {
                        let mut machine: PreparedMachine<'static> =
                            PreparedMachine::empty(options).expect("machine allocates");
                        let id = machine
                            .install_shared(image, ImportBindings::new())
                            .expect("shared install succeeds on this machine's own thread");
                        let run = machine
                            .run_entry(id, ValueId(0), &[], call, RealmId::ROOT)
                            .expect("entry runs against this machine's own root block");
                        (machine.compiled_functions(), run.values)
                    })
                })
                .collect();
            workers
                .into_iter()
                .map(|worker| {
                    let (functions, values) = worker.join().expect("worker thread does not panic");
                    assert!(matches!(
                        values.as_slice(),
                        [tidepool_bridge::HaskellValue::Con(id, fields)]
                            if *id == tidepool_repr::DataConId(953) && fields.is_empty()
                    ));
                    functions
                })
                .collect()
        });
        let paid: Vec<u64> = charged_functions
            .iter()
            .copied()
            .filter(|&functions| functions > 0)
            .collect();
        assert_eq!(
            paid.len(),
            1,
            "codegen must be charged to exactly one of the four machines, not {charged_functions:?}"
        );
    }

    #[test]
    fn two_closed_programs_share_one_machine_across_a_forced_collection() {
        let (mut machine, program_a) = PreparedMachine::new(
            CompiledProgram::compile(&base_program(950)).expect("A compiles"),
            PreparedMachineOptions {
                nursery_bytes: RunOptions::default().nursery_bytes,
            },
        )
        .expect("first program installs");
        let compiled_b = machine
            .compile_for_install(&base_program(951))
            .expect("B compiles against the machine interner");
        let program_b = machine
            .install_program(compiled_b, ImportBindings::new())
            .expect("second program installs alongside the first, on the same machine");

        let options = PreparedCallOptions {
            observation_budget: RunOptions::default().observation_budget,
            collect_before_observation: false,
        };
        let before_a = machine
            .run_entry(program_a, ValueId(0), &[], options, RealmId::ROOT)
            .expect("program A entry before collection");
        let before_b = machine
            .run_entry(program_b, ValueId(0), &[], options, RealmId::ROOT)
            .expect("program B entry before collection");
        assert!(matches!(
            before_a.values.as_slice(),
            [tidepool_bridge::HaskellValue::Con(id, fields)]
                if *id == tidepool_repr::DataConId(950) && fields.is_empty()
        ));
        assert!(matches!(
            before_b.values.as_slice(),
            [tidepool_bridge::HaskellValue::Con(id, fields)]
                if *id == tidepool_repr::DataConId(951) && fields.is_empty()
        ));

        let a_roots_before = machine.persistent_roots_count(program_a);
        let a_tops_before = machine.top_words(program_a);
        assert_eq!(a_roots_before, 1);
        assert_eq!(a_tops_before.len(), 1);
        assert_ne!(a_tops_before[0], 0);
        let b_roots_before = machine.persistent_roots_count(program_b);
        let b_tops = machine.top_words(program_b);
        assert_eq!(b_roots_before, 1);
        assert_eq!(b_tops.len(), 1);
        assert_ne!(b_tops[0], 0);
        // Disjoint, non-overlapping slot ranges: B's own slot can never alias
        // A's, so neither program's generated code can observe the other's
        // table cell.
        assert_ne!(a_tops_before[0], b_tops[0]);

        let collect = PreparedCallOptions {
            collect_before_observation: true,
            ..options
        };
        let after_a = machine
            .run_entry(program_a, ValueId(0), &[], collect, RealmId::ROOT)
            .expect("program A entry after a forced collection");
        let after_b = machine
            .run_entry(program_b, ValueId(0), &[], collect, RealmId::ROOT)
            .expect("program B entry after a forced collection");
        assert!(after_a.collections >= 1);
        assert!(after_b.collections >= 1);
        assert!(matches!(
            after_a.values.as_slice(),
            [tidepool_bridge::HaskellValue::Con(id, fields)]
                if *id == tidepool_repr::DataConId(950) && fields.is_empty()
        ));
        assert!(matches!(
            after_b.values.as_slice(),
            [tidepool_bridge::HaskellValue::Con(id, fields)]
                if *id == tidepool_repr::DataConId(951) && fields.is_empty()
        ));

        // Installing B, and a moving collection driven from either program,
        // never deregistered either program's already-claimed root: same
        // persistent-root count as observed right after each program's own
        // install, and each slot still resolves to a live object. A copying
        // collector relocates the object and rewrites the table cell's
        // *contents* in place -- the cell's own storage address (not checked
        // here) is what must never move, guaranteed by `RootWords` never
        // reallocating after creation -- so the cell's *content* changing is
        // exactly the positive evidence that this invocation's collection
        // really walked and updated this program's root, for BOTH programs,
        // not merely the first one installed. This is the assertion that a
        // silently-skipped `register_persistent_root` for any
        // second-or-later installed program would fail: without a live
        // persistent root, a copying collection has nothing to update in
        // place, so the table cell would keep its pre-collection value even
        // though the bytes it points to (now-abandoned from-space) are no
        // longer valid -- and a values-only assertion after that collection
        // could still coincidentally read back correct data before that
        // stale memory is overwritten by later allocation.
        assert_eq!(machine.persistent_roots_count(program_a), a_roots_before);
        assert_ne!(machine.top_words(program_a)[0], 0);
        assert_ne!(machine.top_words(program_a)[0], a_tops_before[0]);
        assert_eq!(machine.persistent_roots_count(program_b), b_roots_before);
        assert_ne!(machine.top_words(program_b)[0], 0);
        assert_ne!(machine.top_words(program_b)[0], b_tops[0]);
        assert_eq!(machine.disposition(), MachineDisposition::Reusable);
    }

    // ---- S2 acceptance: T1, T2, T3 pass (T2 closed by X2, see its doc -----
    // ---- comment above); T4 is still not attempted -------------------------
    //
    // T4 ("a variant of T2") needs a genuinely static, `StaticImage`-embedded
    // (not nursery-allocated) object reached through a cross-program CLOSURE
    // CALL, plus its own new-fixture cost. The machine-wide `static_regions`
    // union (`tidepool/heap/src/gc/raw.rs`) is exercised by every
    // `PreparedMachine` install and directly by
    // `s2b_a_static_object_is_retained_through_b_via_the_shared_static_region_set`;
    // only the specific proof that a cross-program *closure result* takes
    // that already-stable path is not pinned by a test here.

    /// A constructor with one scalar field, as a zero-argument CAF -- used as
    /// program A's producer for T1 (cross-program managed argument/result).
    fn field_constructor_program(host_id: u64) -> CompiledProgram {
        let mut wire = testing::wire_program();
        wire.signatures[0].results = ResultContract::Returns(vec![RuntimeRep::LiftedRef]);
        wire.constructors.push(ConstructorDecl {
            identity: tidepool_repr::execution_schema::testing::constructor_identity(
                testing::identity("MachineImports", "Field"),
                testing::identity("MachineImports", "Field"),
            ),
            host_id: tidepool_repr::DataConId(host_id),
            result_rep: RuntimeRep::LiftedRef,
            tag: 1,
            family_size: 1,
            field_reps: vec![RuntimeRep::Int(64)],
            strict_fields: vec![true],
            layout: CheckedLayout {
                fields: vec![FieldLayout {
                    rep: RuntimeRep::Int(64),
                    offset: 0,
                }],
                alignment: 8,
                payload_size: 8,
                root_mask: vec![false],
            },
        });
        wire.expressions.nodes[0] = ExprFrame::Construct {
            constructor: ConstructorId(0),
            fields: vec![Atom::Scalar(ScalarLiteral::Int {
                bits: 64,
                bytes: 42_i64.to_be_bytes().to_vec(),
            })],
        };
        let Group::NonRecursive(top) = &mut wire.bindings[0] else {
            unreachable!()
        };
        top.binding.rhs = HeapRhs::Thunk {
            signature: SignatureId(0),
            update: UpdatePolicy::Memoize,
            captures: vec![],
            body: 0,
        };
        let prepared = testing::prepare(wire).expect("field_constructor_program fixture");
        let linked = link_program(prepared, &MachineImports::default())
            .expect("field_constructor_program fixture links");
        CompiledProgram::compile(&linked).expect("field_constructor_program fixture compiles")
    }

    /// A one-argument entry `consume :: LiftedRef -> LiftedRef` that
    /// allocates 32 throwaway constructors (forcing a collection in a tiny
    /// nursery) before returning its own managed argument unchanged -- used
    /// as program B for T1.
    fn managed_argument_consumer_program() -> tidepool_repr::execution_schema::LinkedProgram {
        let mut wire = testing::wire_program();
        wire.signatures[0] = Signature {
            arguments: vec![RuntimeRep::LiftedRef],
            results: ResultContract::Returns(vec![RuntimeRep::LiftedRef]),
        };
        wire.constructors.push(ConstructorDecl {
            identity: tidepool_repr::execution_schema::testing::constructor_identity(
                testing::identity("MachineImports", "Filler"),
                testing::identity("MachineImports", "Filler"),
            ),
            host_id: tidepool_repr::DataConId(971),
            result_rep: RuntimeRep::LiftedRef,
            tag: 1,
            family_size: 1,
            field_reps: vec![],
            strict_fields: vec![],
            layout: CheckedLayout {
                fields: vec![],
                alignment: 1,
                payload_size: 0,
                root_mask: vec![],
            },
        });
        wire.expressions.nodes[0] =
            ExprFrame::Return(vec![Atom::Ref(ValueRef::Local(ValueId(99)))]);
        let mut body = 0;
        for id in 0..32 {
            wire.expressions.nodes.push(ExprFrame::Let {
                bindings: Group::NonRecursive(HeapBinding {
                    id: ValueId(100 + id),
                    rhs: HeapRhs::Constructor {
                        constructor: ConstructorId(0),
                        fields: vec![],
                    },
                }),
                body,
            });
            body = wire.expressions.nodes.len() - 1;
        }
        let Group::NonRecursive(top) = &mut wire.bindings[0] else {
            unreachable!()
        };
        top.binding.rhs = HeapRhs::Function {
            signature: SignatureId(0),
            parameters: vec![ValueId(99)],
            captures: vec![],
            body,
        };
        let prepared = testing::prepare(wire).expect("managed_argument_consumer_program fixture");
        link_program(prepared, &MachineImports::default())
            .expect("managed_argument_consumer_program fixture links")
    }

    #[test]
    fn t1_managed_argument_crosses_installed_programs_with_identity_preserved() {
        let (mut machine, program_a) = PreparedMachine::new(
            field_constructor_program(980),
            PreparedMachineOptions { nursery_bytes: 64 },
        )
        .expect("A installs");
        let program_b = install_linked(
            &mut machine,
            &managed_argument_consumer_program(),
            ImportBindings::new(),
        )
        .expect("B (64-byte-class nursery pressure via 32 allocations) installs alongside A");

        let call = PreparedCallOptions {
            observation_budget: RunOptions::default().observation_budget,
            collect_before_observation: false,
        };
        let produced = machine
            .run_entry_retained(program_a, ValueId(0), &[], call, RealmId::ROOT)
            .expect("A produces a retained constructor with a field");
        let [PreparedResult::Managed(handle)] = produced.values.as_slice() else {
            panic!("A must return one managed constructor");
        };
        let original_pointer = machine
            .handle_current_pointer(*handle)
            .expect("A's handle is live");

        let consumed = machine
            .run_entry_retained(
                program_b,
                ValueId(0),
                &[PreparedInput::Managed(*handle)],
                call,
                RealmId::ROOT,
            )
            .expect("B accepts A's handle as a managed argument");
        assert!(
            consumed.collections >= 1,
            "B's 32 throwaway allocations in a tiny nursery must force at least one collection"
        );
        let [PreparedResult::Managed(returned)] = consumed.values.as_slice() else {
            panic!("B must retain the returned argument");
        };

        let PreparedOuter::Constructor { identity, .. } = machine
            .inspect_outer(*returned, RealmId::ROOT)
            .expect("the returned handle inspects through the machine-wide union");
        assert_eq!(
            identity,
            tidepool_repr::DataConId(980),
            "the value crossing programs keeps A's constructor identity"
        );
        let returned_pointer = machine
            .handle_current_pointer(*returned)
            .expect("B's returned handle is live");
        assert_eq!(
            original_pointer, returned_pointer,
            "identity, not a copy: B returned the SAME heap object A produced"
        );

        // Repeat after a forced collection driven from A's own entry: an
        // already-stable (old-space) pointer must not move, and both
        // handles must still agree.
        let after = machine
            .run_entry(
                program_a,
                ValueId(0),
                &[],
                PreparedCallOptions {
                    collect_before_observation: true,
                    ..call
                },
                RealmId::ROOT,
            )
            .expect("A's own entry still runs and forces a collection");
        assert!(after.collections >= 1);
        assert_eq!(
            machine.handle_current_pointer(*handle),
            machine.handle_current_pointer(*returned)
        );
        assert_eq!(
            machine.handle_current_pointer(*handle),
            Some(original_pointer)
        );

        assert!(machine.release(*handle));
        assert!(machine.release(*returned));
        assert_eq!(machine.handle_count(), 0);
    }

    #[test]
    fn t3_install_failure_after_registries_extend_leaves_every_installed_program_functional() {
        // A tiny forced ceiling makes ANY nonzero second-program heap-top
        // reserve exceed it, deterministically, regardless of exact object
        // byte sizes -- see `collect_prepared`'s `reserve > ceiling` check
        // (tidepool/codegen/src/host_fns/gc.rs), which this override targets
        // without needing a multi-gigabyte test program.
        crate::host_fns::set_max_heap_bytes_for_test(8);
        let (mut machine, program_a) = PreparedMachine::new(
            first(&base_program(990)),
            PreparedMachineOptions {
                nursery_bytes: RunOptions::default().nursery_bytes,
            },
        )
        .expect("A installs");
        let call = PreparedCallOptions {
            observation_budget: RunOptions::default().observation_budget,
            collect_before_observation: false,
        };
        machine
            .run_entry(program_a, ValueId(0), &[], call, RealmId::ROOT)
            .expect("A runs once before B's install is attempted");
        let a_roots_before = machine.persistent_roots_count(program_a);
        let total_roots_before = machine.total_persistent_roots();
        let candidate = machine
            .compile_for_install(&base_program(991))
            .expect("B compiles for install");
        let candidate_descriptor = Arc::downgrade(&candidate.interned_constructors[0].1);
        let error = machine
            .install_program(candidate, ImportBindings::new())
            .expect_err("B's heap-top reserve cannot fit under the forced test ceiling, even after a collection");
        crate::host_fns::clear_max_heap_bytes_override();

        assert!(matches!(
            error,
            ExecutionError::Runtime(failure)
                if failure.disposition == MachineDisposition::Reusable
        ));
        assert_eq!(machine.disposition(), MachineDisposition::Reusable);
        assert!(
            candidate_descriptor.upgrade().is_none(),
            "failed install must release candidate descriptor ownership"
        );
        assert_eq!(machine.persistent_roots_count(program_a), a_roots_before);
        // The candidate's block roots were deregistered with the rollback,
        // before the block itself dropped with the candidate.
        assert_eq!(
            machine.total_persistent_roots(),
            total_roots_before,
            "a rejected install leaves no root registered"
        );
        let handle = machine
            .retain_top(program_a, ValueId(0))
            .expect("failed install leaves no pending collection failure");
        assert_eq!(machine.close_realm(RealmId::ROOT), (0, 0));
        assert!(machine.handle_root(handle).is_some());
        install_linked(&mut machine, &base_program(992), ImportBindings::new())
            .expect("a new install succeeds without running an entry first");
        assert!(machine.release(handle));

        let result = machine
            .run_entry(
                program_a,
                ValueId(0),
                &[],
                PreparedCallOptions {
                    collect_before_observation: true,
                    ..call
                },
                RealmId::ROOT,
            )
            .expect(
                "A still runs correctly with collect_before_observation after the rejected install",
            );
        assert!(matches!(
            result.values.as_slice(),
            [tidepool_bridge::HaskellValue::Con(id, fields)]
                if *id == tidepool_repr::DataConId(990) && fields.is_empty()
        ));
    }

    /// Program A for T2: a memoized CAF `producer` returning
    /// `Envelope(f, unforced)`, where `f` is a zero-argument closure
    /// (reachable only through the constructor field, never forced by
    /// inspection) whose body -- once actually CALLED -- allocates 32
    /// throwaway constructors before constructing and returning a fresh,
    /// distinctly-tagged `MakeResult` value. Mirrors
    /// `outer_with_function_field_program`'s shape.
    fn closure_producer_program() -> CompiledProgram {
        let mut wire = testing::wire_program();
        wire.signatures[0].results = ResultContract::Returns(vec![RuntimeRep::LiftedRef]);
        wire.signatures.push(Signature {
            arguments: vec![],
            results: ResultContract::Returns(vec![RuntimeRep::LiftedRef]),
        });
        wire.constructors.push(ConstructorDecl {
            identity: tidepool_repr::execution_schema::testing::constructor_identity(
                testing::identity("MachineClosure", "Envelope"),
                testing::identity("MachineClosure", "Envelope"),
            ),
            host_id: tidepool_repr::DataConId(981),
            result_rep: RuntimeRep::LiftedRef,
            tag: 1,
            family_size: 1,
            field_reps: vec![RuntimeRep::LiftedRef, RuntimeRep::LiftedRef],
            strict_fields: vec![false, false],
            layout: CheckedLayout {
                fields: vec![
                    FieldLayout {
                        rep: RuntimeRep::LiftedRef,
                        offset: 0,
                    },
                    FieldLayout {
                        rep: RuntimeRep::LiftedRef,
                        offset: 8,
                    },
                ],
                alignment: 8,
                payload_size: 16,
                root_mask: vec![true, true],
            },
        });
        wire.constructors.push(ConstructorDecl {
            identity: tidepool_repr::execution_schema::testing::constructor_identity(
                testing::identity("MachineClosure", "Unit"),
                testing::identity("MachineClosure", "Unit"),
            ),
            host_id: tidepool_repr::DataConId(982),
            result_rep: RuntimeRep::LiftedRef,
            tag: 1,
            family_size: 1,
            field_reps: vec![],
            strict_fields: vec![],
            layout: CheckedLayout {
                fields: vec![],
                alignment: 1,
                payload_size: 0,
                root_mask: vec![],
            },
        });
        wire.constructors.push(ConstructorDecl {
            identity: tidepool_repr::execution_schema::testing::constructor_identity(
                testing::identity("MachineClosure", "MakeResult"),
                testing::identity("MachineClosure", "MakeResult"),
            ),
            host_id: tidepool_repr::DataConId(983),
            result_rep: RuntimeRep::LiftedRef,
            tag: 1,
            family_size: 1,
            field_reps: vec![],
            strict_fields: vec![],
            layout: CheckedLayout {
                fields: vec![],
                alignment: 1,
                payload_size: 0,
                root_mask: vec![],
            },
        });
        // node 0: Envelope(f, unforced) -- producer's body.
        // node 1: MakeResult -- the seed f's let-chain wraps.
        // node 2: Unit -- unforced's body.
        wire.expressions.nodes = vec![
            ExprFrame::Construct {
                constructor: ConstructorId(0),
                fields: vec![
                    Atom::Ref(ValueRef::Local(ValueId(1))),
                    Atom::Ref(ValueRef::Local(ValueId(2))),
                ],
            },
            ExprFrame::Construct {
                constructor: ConstructorId(2),
                fields: vec![],
            },
            ExprFrame::Construct {
                constructor: ConstructorId(1),
                fields: vec![],
            },
        ];
        let mut f_body = 1;
        for id in 0..32 {
            wire.expressions.nodes.push(ExprFrame::Let {
                bindings: Group::NonRecursive(HeapBinding {
                    id: ValueId(200 + id),
                    rhs: HeapRhs::Constructor {
                        constructor: ConstructorId(1),
                        fields: vec![],
                    },
                }),
                body: f_body,
            });
            f_body = wire.expressions.nodes.len() - 1;
        }
        wire.bindings = vec![
            Group::NonRecursive(TopBinding {
                identity: testing::identity("MachineClosure", "producer"),
                binding: HeapBinding {
                    id: ValueId(0),
                    rhs: HeapRhs::Thunk {
                        signature: SignatureId(0),
                        update: UpdatePolicy::Memoize,
                        captures: vec![],
                        body: 0,
                    },
                },
            }),
            Group::NonRecursive(TopBinding {
                identity: testing::identity("MachineClosure", "f"),
                binding: HeapBinding {
                    id: ValueId(1),
                    rhs: HeapRhs::Function {
                        signature: SignatureId(1),
                        parameters: vec![],
                        captures: vec![],
                        body: f_body,
                    },
                },
            }),
            Group::NonRecursive(TopBinding {
                identity: testing::identity("MachineClosure", "unforced"),
                binding: HeapBinding {
                    id: ValueId(2),
                    rhs: HeapRhs::Thunk {
                        signature: SignatureId(0),
                        update: UpdatePolicy::SingleEntry,
                        captures: vec![],
                        body: 2,
                    },
                },
            }),
        ];
        let prepared = testing::prepare(wire).expect("closure_producer_program fixture");
        let linked = link_program(prepared, &MachineImports::default())
            .expect("closure_producer_program fixture links");
        CompiledProgram::compile(&linked).expect("closure_producer_program fixture compiles")
    }

    /// Program B for T2: a one-argument entry `caller :: LiftedRef ->
    /// LiftedRef` that calls its argument as a zero-argument closure through
    /// `emit_exact_call`'s generic dispatcher (a `Local` callee, never a
    /// same-program top reference) and returns the call's own result in tail
    /// position (no separate `Return` needed -- `ExprFrame::Call` at body
    /// position already finishes the entry).
    fn closure_caller_program() -> tidepool_repr::execution_schema::LinkedProgram {
        let mut wire = testing::wire_program();
        wire.signatures[0] = Signature {
            arguments: vec![RuntimeRep::LiftedRef],
            results: ResultContract::Returns(vec![RuntimeRep::LiftedRef]),
        };
        wire.signatures.push(Signature {
            arguments: vec![],
            results: ResultContract::Returns(vec![RuntimeRep::LiftedRef]),
        });
        wire.expressions.nodes[0] = ExprFrame::Call {
            callee: Atom::Ref(ValueRef::Local(ValueId(50))),
            signature: SignatureId(1),
            arguments: vec![],
        };
        let Group::NonRecursive(top) = &mut wire.bindings[0] else {
            unreachable!()
        };
        top.binding.rhs = HeapRhs::Function {
            signature: SignatureId(0),
            parameters: vec![ValueId(50)],
            captures: vec![],
            body: 0,
        };
        let prepared = testing::prepare(wire).expect("closure_caller_program fixture");
        link_program(prepared, &MachineImports::default())
            .expect("closure_caller_program fixture links")
    }

    /// HISTORY: at S2 this test was a pinned `#[ignore]`d FINDING, not a
    /// regression from this card. `emit_exact_call`'s dispatcher
    /// (`apply.rs::emit_dispatchers`, the terminal fallback) matched the
    /// entered callee's header word against ONLY the COMPILING program's own
    /// `plan.functions`/`plan.pap_layouts` -- a closed, closed-world table
    /// baked in at that program's own codegen time. A closure produced by a
    /// DIFFERENT installed program had a descriptor that program never
    /// declared, so the match loop found nothing and fell through to
    /// `emit_bad_state` -> `BadThunkState(0)`, Unavailable. S2's shared
    /// `DescriptorSpace` fixed GC-time recognition (the collector walking an
    /// object by tag) -- a different concern from compile-time call-target
    /// recognition (which native function to jump to), which this test needed
    /// but S2 alone did not provide.
    ///
    /// X2 closes it: `apply.rs::emit_dispatchers`' terminal fallback now
    /// calls the host fn `prepared_resolve_call(vmctx, header, demand)`,
    /// and `PreparedMachine::install` publishes machine-wide dispatch records via
    /// `MachineState::register_prepared_entries` as its LAST step, so a
    /// foreign callee this machine actually owns resolves and its code runs
    /// with the caller's frame live. Only a genuine signature mismatch or an
    /// unowned header still misses (see
    /// `x2_foreign_callee_with_mismatching_signature_is_a_typed_reusable_failure`).
    #[test]
    fn t2_closure_crosses_programs_and_collects_inside_the_producing_program() {
        let (mut machine, program_a) = PreparedMachine::new(
            closure_producer_program(),
            PreparedMachineOptions { nursery_bytes: 128 },
        )
        .expect("A installs");
        let program_b = install_linked(
            &mut machine,
            &closure_caller_program(),
            ImportBindings::new(),
        )
        .expect(
            "B installs alongside A, extending the shared descriptor space and stack-map chain",
        );

        let call = PreparedCallOptions {
            observation_budget: 0,
            collect_before_observation: true,
        };
        let produced = machine
            .run_entry_retained(program_a, ValueId(0), &[], call, RealmId::ROOT)
            .expect("A produces its Envelope(f, unforced)");
        let [PreparedResult::Managed(outer)] = produced.values.as_slice() else {
            panic!("A's producer must return one managed Envelope");
        };
        let PreparedOuter::Constructor { identity, fields } = machine
            .inspect_outer(*outer, RealmId::ROOT)
            .expect("A's outer inspects without forcing its callable field");
        assert_eq!(identity, tidepool_repr::DataConId(981));
        let [PreparedResult::Managed(f), PreparedResult::Managed(unforced)] = fields.as_slice()
        else {
            panic!("Envelope's fields must both remain retained, opaque managed handles");
        };

        let called = machine
            .run_entry_retained(
                program_b,
                ValueId(0),
                &[PreparedInput::Managed(*f)],
                call,
                RealmId::ROOT,
            )
            .expect(
                "B calls A's closure through the shared dispatcher; A's code runs with B's frame live",
            );
        assert!(
            called.collections >= 1,
            "f's 32 allocations, running as B's callee, must force a collection that walks BOTH \
             B's calling frame and A's executing frame -- this is the proof that the stack-map \
             chain (not just the first program's registry) is consulted"
        );
        let [PreparedResult::Managed(result)] = called.values.as_slice() else {
            panic!("the call's result must be retained as one managed value");
        };
        let PreparedOuter::Constructor {
            identity: result_identity,
            ..
        } = machine
            .inspect_outer(*result, RealmId::ROOT)
            .expect("the call's result inspects through the machine-wide descriptor union");
        assert_eq!(
            result_identity,
            tidepool_repr::DataConId(983),
            "the returned value is A's fresh MakeResult constructor"
        );

        assert!(machine.release(*outer));
        assert!(machine.release(*f));
        assert!(machine.release(*unforced));
        assert!(machine.release(*result));
        assert_eq!(machine.handle_count(), 0);
    }

    /// Program B' for the X2 signature-mismatch test: like
    /// [`closure_caller_program`] but applies its first argument TO its
    /// second through a one-argument call site. A's `f` is a zero-argument
    /// function, so the call-site signature (argument reps and result
    /// contract) can never match A's exported one.
    fn closure_miscaller_program() -> tidepool_repr::execution_schema::LinkedProgram {
        let mut wire = testing::wire_program();
        wire.signatures[0] = Signature {
            arguments: vec![RuntimeRep::LiftedRef, RuntimeRep::LiftedRef],
            results: ResultContract::Returns(vec![RuntimeRep::LiftedRef]),
        };
        wire.signatures.push(Signature {
            arguments: vec![RuntimeRep::LiftedRef],
            results: ResultContract::Returns(vec![RuntimeRep::LiftedRef]),
        });
        wire.expressions.nodes[0] = ExprFrame::Call {
            callee: Atom::Ref(ValueRef::Local(ValueId(50))),
            signature: SignatureId(1),
            arguments: vec![Atom::Ref(ValueRef::Local(ValueId(51)))],
        };
        let Group::NonRecursive(top) = &mut wire.bindings[0] else {
            unreachable!()
        };
        top.binding.rhs = HeapRhs::Function {
            signature: SignatureId(0),
            parameters: vec![ValueId(50), ValueId(51)],
            captures: vec![],
            body: 0,
        };
        let prepared = testing::prepare(wire).expect("closure_miscaller_program fixture");
        link_program(prepared, &MachineImports::default())
            .expect("closure_miscaller_program fixture links")
    }

    /// X2: a foreign callee the machine knows but cannot serve at this call
    /// site (here: an arity/signature mismatch) is an ordinary, reusable
    /// `UnresolvedCallee`. The
    /// decision is made before any code of A runs and the heap is untouched,
    /// so the machine latch stays clear and the next entry succeeds. Pins the
    /// two halves of that contract that were previously wrong: the miss block
    /// must not record a second (`BadThunkState`) cause, and a reusable cause
    /// must never latch.
    #[test]
    fn x2_foreign_callee_with_mismatching_signature_is_a_typed_reusable_failure() {
        let (mut machine, program_a) = PreparedMachine::new(
            closure_producer_program(),
            PreparedMachineOptions {
                nursery_bytes: 4096,
            },
        )
        .expect("A installs");
        let program_b = install_linked(
            &mut machine,
            &closure_miscaller_program(),
            ImportBindings::new(),
        )
        .expect("B' installs alongside A");
        let call = PreparedCallOptions {
            observation_budget: 0,
            collect_before_observation: true,
        };
        let produced = machine
            .run_entry_retained(program_a, ValueId(0), &[], call, RealmId::ROOT)
            .expect("A produces its Envelope(f, unforced)");
        let [PreparedResult::Managed(outer)] = produced.values.as_slice() else {
            panic!("A's producer must return one managed Envelope");
        };
        let PreparedOuter::Constructor { fields, .. } = machine
            .inspect_outer(*outer, RealmId::ROOT)
            .expect("A's outer inspects");
        let [PreparedResult::Managed(f), PreparedResult::Managed(unforced)] = fields.as_slice()
        else {
            panic!("Envelope's fields must both be managed handles");
        };

        let error = machine
            .run_entry_retained(
                program_b,
                ValueId(0),
                &[
                    PreparedInput::Managed(*f),
                    PreparedInput::Managed(*unforced),
                ],
                call,
                RealmId::ROOT,
            )
            .expect_err(
                "a one-argument application of a zero-argument foreign closure cannot resolve",
            );
        let ExecutionError::Runtime(failure) = error else {
            panic!("the failure is the machine-reported runtime cause, got {error:?}");
        };
        assert_eq!(failure.cause, RuntimeError::UnresolvedCallee);
        assert_eq!(failure.disposition, MachineDisposition::Reusable);
        assert_eq!(machine.disposition(), MachineDisposition::Reusable);
        assert_eq!(
            machine.failure(),
            None,
            "a reusable cause is the call's outcome, never the machine latch"
        );

        // The very next observation and entry see a clean machine.
        let PreparedOuter::Constructor {
            identity,
            fields: fields_again,
        } = machine
            .inspect_outer(*outer, RealmId::ROOT)
            .expect("observation after a reusable failure reports the value, not a stale cause");
        assert_eq!(identity, tidepool_repr::DataConId(981));
        for field in fields_again {
            let PreparedResult::Managed(handle) = field else {
                panic!("Envelope's fields are managed");
            };
            assert!(machine.release(handle));
        }
        let again = machine
            .run_entry_retained(program_a, ValueId(0), &[], call, RealmId::ROOT)
            .expect("A's entry runs again on the still-reusable machine");
        let [PreparedResult::Managed(outer_again)] = again.values.as_slice() else {
            panic!("A's producer must return one managed Envelope");
        };

        assert!(machine.release(*outer));
        assert!(machine.release(*f));
        assert!(machine.release(*unforced));
        assert!(machine.release(*outer_again));
        assert_eq!(machine.handle_count(), 0);
    }

    /// A for the G0 scalar-return test: a zero-argument FUNCTION (not a
    /// thunk) top returning the raw `Int(64)` 7, retained as a value so B
    /// can apply it as a dynamic callee.
    fn scalar_returning_function_program() -> CompiledProgram {
        let mut wire = testing::wire_program();
        wire.expressions.nodes[0] = ExprFrame::Return(vec![Atom::Scalar(ScalarLiteral::Int {
            bits: 64,
            bytes: 7_i64.to_be_bytes().to_vec(),
        })]);
        let prepared = testing::prepare(wire).expect("scalar function fixture");
        let linked = link_program(prepared, &MachineImports::default())
            .expect("scalar function fixture links");
        CompiledProgram::compile(&linked).expect("scalar function fixture compiles")
    }

    /// B for the G0 scalar-return test: entry `(LiftedRef) -> Int(64)`
    /// applying its argument as `() -> Int(64)`. B declares NO function of
    /// the demanded shape, so before G0 admission refused the whole program
    /// (`admission_admits_a_dynamic_callee_without_a_locally_shaped_function`
    /// pins the admission half; this fixture proves the runtime half).
    fn scalar_dynamic_caller_program() -> tidepool_repr::execution_schema::LinkedProgram {
        let mut wire = testing::wire_program();
        wire.signatures[0] = Signature {
            arguments: vec![RuntimeRep::LiftedRef],
            results: ResultContract::Returns(vec![RuntimeRep::Int(64)]),
        };
        wire.signatures.push(Signature {
            arguments: vec![],
            results: ResultContract::Returns(vec![RuntimeRep::Int(64)]),
        });
        wire.expressions.nodes[0] = ExprFrame::Call {
            callee: Atom::Ref(ValueRef::Local(ValueId(50))),
            signature: SignatureId(1),
            arguments: vec![],
        };
        let Group::NonRecursive(top) = &mut wire.bindings[0] else {
            unreachable!()
        };
        top.binding.rhs = HeapRhs::Function {
            signature: SignatureId(0),
            parameters: vec![ValueId(50)],
            captures: vec![],
            body: 0,
        };
        let prepared = testing::prepare(wire).expect("scalar dynamic caller fixture");
        link_program(prepared, &MachineImports::default())
            .expect("scalar dynamic caller fixture links")
    }

    /// G0: a dynamic callee whose demanded shape matches NO local function
    /// is admitted and served through the machine-wide resolver -- the
    /// scalar-returning shape stage F recorded as an unexplained
    /// `Unsupported`, now explained (closed-world admission) and closed.
    #[test]
    fn g0_dynamic_scalar_returning_call_resolves_a_foreign_function() {
        let (mut machine, program_a) = PreparedMachine::new(
            scalar_returning_function_program(),
            PreparedMachineOptions {
                nursery_bytes: 4096,
            },
        )
        .expect("A installs");
        let function = machine
            .retain_top(program_a, ValueId(0))
            .expect("A's function top is retained as a value");
        let program_b = install_linked(
            &mut machine,
            &scalar_dynamic_caller_program(),
            ImportBindings::new(),
        )
        .expect("B installs: its dynamic call is admitted without a locally shaped function");
        let call = PreparedCallOptions {
            observation_budget: 0,
            collect_before_observation: false,
        };
        let called = machine
            .run_entry_retained(
                program_b,
                ValueId(0),
                &[PreparedInput::Managed(function)],
                call,
                RealmId::ROOT,
            )
            .expect("B applies A's function through the resolver and gets its scalar back");
        assert_eq!(called.values.as_slice(), &[PreparedResult::Scalar(7)]);
        assert_eq!(machine.disposition(), MachineDisposition::Reusable);
        assert!(machine.release(function));
        assert_eq!(machine.handle_count(), 0);
    }

    fn thunk_to_closure_identity() -> SymbolIdentity {
        testing::identity("ThunkToClosure", "makeClosure")
    }

    /// A for the forced-environment test: a memoized CAF whose body builds a
    /// `Ready` constructor `y` and returns a closure `f = \() -> y` that
    /// CAPTURES `y`. Imported unforced, so a caller's dispatcher must enter
    /// it before applying the function it evaluates to -- and must apply
    /// that function with its OWN environment, not the thunk's.
    fn thunk_to_closure_program() -> CompiledProgram {
        let mut wire = testing::wire_program();
        wire.signatures[0].results = ResultContract::Returns(vec![RuntimeRep::LiftedRef]);
        wire.constructors.push(ConstructorDecl {
            identity: tidepool_repr::execution_schema::testing::constructor_identity(
                testing::identity("ThunkToClosure", "Ready"),
                testing::identity("ThunkToClosure", "Ready"),
            ),
            host_id: tidepool_repr::DataConId(1_301),
            result_rep: RuntimeRep::LiftedRef,
            tag: 1,
            family_size: 1,
            field_reps: vec![],
            strict_fields: vec![],
            layout: CheckedLayout {
                fields: vec![],
                alignment: 1,
                payload_size: 0,
                root_mask: vec![],
            },
        });
        wire.expressions.nodes = vec![
            // node 0: f's body returns its captured `y`.
            ExprFrame::Return(vec![Atom::Ref(ValueRef::Local(ValueId(301)))]),
            // node 1: the let body returns `f`.
            ExprFrame::Return(vec![Atom::Ref(ValueRef::Local(ValueId(302)))]),
            // node 2: let f = \() -> y (captures y) in node 1.
            ExprFrame::Let {
                bindings: Group::NonRecursive(HeapBinding {
                    id: ValueId(302),
                    rhs: HeapRhs::Function {
                        signature: SignatureId(0),
                        parameters: vec![],
                        captures: vec![ValueRef::Local(ValueId(301))],
                        body: 0,
                    },
                }),
                body: 1,
            },
            // node 3: let y = Ready in node 2.
            ExprFrame::Let {
                bindings: Group::NonRecursive(HeapBinding {
                    id: ValueId(301),
                    rhs: HeapRhs::Constructor {
                        constructor: ConstructorId(0),
                        fields: vec![],
                    },
                }),
                body: 2,
            },
        ];
        let Group::NonRecursive(top) = &mut wire.bindings[0] else {
            unreachable!()
        };
        top.identity = thunk_to_closure_identity();
        top.binding.rhs = HeapRhs::Thunk {
            signature: SignatureId(0),
            update: UpdatePolicy::Memoize,
            captures: vec![],
            body: 3,
        };
        let prepared = testing::prepare(wire).expect("thunk-to-closure fixture");
        let linked = link_program(prepared, &MachineImports::default())
            .expect("thunk-to-closure fixture links");
        CompiledProgram::compile(&linked).expect("thunk-to-closure fixture compiles")
    }

    /// B for the forced-environment test: its entry calls the imported,
    /// still-unforced global DIRECTLY (`ValueRef::Global` callee) at
    /// `() -> LiftedRef`. B declares no function of that shape, so the call
    /// is served entirely by the dispatcher's enter-then-resolve fallback.
    fn direct_import_caller_program(
        identity: SymbolIdentity,
    ) -> tidepool_repr::execution_schema::LinkedProgram {
        direct_import_caller_program_with_heap_top(identity, false)
    }

    fn direct_import_caller_program_with_heap_top(
        identity: SymbolIdentity,
        with_heap_top: bool,
    ) -> tidepool_repr::execution_schema::LinkedProgram {
        let mut wire = testing::wire_program();
        wire.signatures[0] = Signature {
            arguments: vec![],
            results: ResultContract::Returns(vec![RuntimeRep::LiftedRef]),
        };
        wire.globals = vec![GlobalDecl {
            identity: identity.clone(),
            rep: RuntimeRep::LiftedRef,
            entry_signature: None,
            required_evaluated: false,
            required_generation: None,
        }];
        wire.expressions.nodes[0] = ExprFrame::Call {
            callee: Atom::Ref(ValueRef::Global(GlobalId(0))),
            signature: SignatureId(0),
            arguments: vec![],
        };
        if with_heap_top {
            wire.constructors.push(ConstructorDecl {
                identity: tidepool_repr::execution_schema::testing::constructor_identity(
                    testing::identity("ParcelRollback", "Unused"),
                    testing::identity("ParcelRollback", "Unused"),
                ),
                host_id: tidepool_repr::DataConId(7_960),
                result_rep: RuntimeRep::LiftedRef,
                tag: 1,
                family_size: 1,
                field_reps: vec![RuntimeRep::LiftedRef],
                strict_fields: vec![false],
                layout: CheckedLayout {
                    fields: vec![FieldLayout {
                        rep: RuntimeRep::LiftedRef,
                        offset: 0,
                    }],
                    alignment: 8,
                    payload_size: 8,
                    root_mask: vec![true],
                },
            });
            wire.bindings.push(Group::NonRecursive(TopBinding {
                identity: testing::identity("ParcelRollback", "unusedTop"),
                binding: HeapBinding {
                    id: ValueId(50),
                    rhs: HeapRhs::Constructor {
                        constructor: ConstructorId(0),
                        fields: vec![Atom::Ref(ValueRef::Global(GlobalId(0)))],
                    },
                },
            }));
        }
        let prepared = testing::prepare(wire).expect("direct import caller fixture");
        let mut imports = MachineImports::default();
        imports.values.insert(
            identity.clone(),
            ImportedValue {
                identity,
                rep: RuntimeRep::LiftedRef,
                entry_signature: None,
                evaluated: false,
                generation: 0,
            },
        );
        link_program(prepared, &imports).expect("direct import caller fixture links")
    }

    /// The foreign-resolution fallback applies the ENTERED callee. B calls
    /// A's unforced CAF directly; the dispatcher enters it (running A's body
    /// through `prepared_resolve_enter`), gets the closure `f`, resolves
    /// `f`'s code machine-wide, and must pass `f` -- not the original thunk --
    /// as the environment `f` reads its captured `y` from. Passing the
    /// thunk made `f` load its capture out of the thunk's own payload.
    #[test]
    fn foreign_resolution_applies_the_entered_closure_not_the_thunk() {
        let (mut machine, program_a) = PreparedMachine::new(
            thunk_to_closure_program(),
            PreparedMachineOptions {
                nursery_bytes: 4096,
            },
        )
        .expect("A installs");
        let thunk = machine
            .retain_top(program_a, ValueId(0))
            .expect("A's unforced CAF is retained without running it");
        let mut imports = ImportBindings::new();
        imports.insert(thunk_to_closure_identity(), thunk);
        let program_b = install_linked(
            &mut machine,
            &direct_import_caller_program(thunk_to_closure_identity()),
            imports,
        )
        .expect("B installs, importing A's unforced CAF");
        let call = PreparedCallOptions {
            observation_budget: RunOptions::default().observation_budget,
            collect_before_observation: true,
        };
        let called = machine
            .run_entry_retained(program_b, ValueId(0), &[], call, RealmId::ROOT)
            .expect("B's direct call enters A's CAF and applies the closure it evaluates to");
        let [PreparedResult::Managed(result)] = called.values.as_slice() else {
            panic!("the call returns one managed value");
        };
        let PreparedOuter::Constructor { identity, .. } = machine
            .inspect_outer(*result, RealmId::ROOT)
            .expect("the closure's captured constructor inspects");
        assert_eq!(
            identity,
            tidepool_repr::DataConId(1_301),
            "the closure returned its own captured Ready, read from its own environment"
        );
        assert_eq!(machine.disposition(), MachineDisposition::Reusable);
        assert!(machine.release(*result));
        assert!(machine.release(thunk));
        assert_eq!(machine.handle_count(), 0);
    }

    fn x2b_thunk_producer_identity() -> SymbolIdentity {
        testing::identity("X2ThunkForce", "producer")
    }

    /// Program A for X2b: a memoized CAF `producer :: () -> LiftedRef` whose
    /// body allocates 32 throwaway `Filler` constructors (forcing a
    /// collection under a tiny nursery) before constructing and returning a
    /// fresh `Ready` value. This top is retained via
    /// [`PreparedMachine::retain_top`] WITHOUT running it, so the handle B
    /// imports really is still an unforced thunk.
    fn x2b_thunk_producer_program() -> CompiledProgram {
        let mut wire = testing::wire_program();
        wire.signatures[0].results = ResultContract::Returns(vec![RuntimeRep::LiftedRef]);
        wire.constructors.push(ConstructorDecl {
            identity: tidepool_repr::execution_schema::testing::constructor_identity(
                testing::identity("X2ThunkForce", "Filler"),
                testing::identity("X2ThunkForce", "Filler"),
            ),
            host_id: tidepool_repr::DataConId(994),
            result_rep: RuntimeRep::LiftedRef,
            tag: 1,
            family_size: 1,
            field_reps: vec![],
            strict_fields: vec![],
            layout: CheckedLayout {
                fields: vec![],
                alignment: 1,
                payload_size: 0,
                root_mask: vec![],
            },
        });
        wire.constructors.push(ConstructorDecl {
            identity: tidepool_repr::execution_schema::testing::constructor_identity(
                testing::identity("X2ThunkForce", "Ready"),
                testing::identity("X2ThunkForce", "Ready"),
            ),
            host_id: tidepool_repr::DataConId(995),
            result_rep: RuntimeRep::LiftedRef,
            tag: 1,
            family_size: 1,
            field_reps: vec![],
            strict_fields: vec![],
            layout: CheckedLayout {
                fields: vec![],
                alignment: 1,
                payload_size: 0,
                root_mask: vec![],
            },
        });
        wire.expressions.nodes[0] = ExprFrame::Construct {
            constructor: ConstructorId(1),
            fields: vec![],
        };
        let mut body = 0;
        for id in 0..32 {
            wire.expressions.nodes.push(ExprFrame::Let {
                bindings: Group::NonRecursive(HeapBinding {
                    id: ValueId(200 + id),
                    rhs: HeapRhs::Constructor {
                        constructor: ConstructorId(0),
                        fields: vec![],
                    },
                }),
                body,
            });
            body = wire.expressions.nodes.len() - 1;
        }
        let Group::NonRecursive(top) = &mut wire.bindings[0] else {
            unreachable!()
        };
        top.identity = x2b_thunk_producer_identity();
        top.binding.rhs = HeapRhs::Thunk {
            signature: SignatureId(0),
            update: UpdatePolicy::Memoize,
            captures: vec![],
            body,
        };
        let prepared = testing::prepare(wire).expect("x2b thunk producer fixture");
        let linked = link_program(prepared, &MachineImports::default())
            .expect("x2b thunk producer fixture links");
        CompiledProgram::compile(&linked).expect("x2b thunk producer fixture compiles")
    }

    /// Program B for X2b: a zero-argument entry that does nothing but
    /// `Enter` the imported (still-unforced) global -- forcing it through
    /// this program's own generated `prepared_enter` state machine, which
    /// recognizes nothing of its own and falls back to
    /// `prepared_resolve_enter` (X2's cross-program enter resolution).
    fn x2b_enter_consumer_program(
        identity: SymbolIdentity,
    ) -> tidepool_repr::execution_schema::LinkedProgram {
        let mut wire = testing::wire_program();
        wire.signatures[0] = Signature {
            arguments: vec![],
            results: ResultContract::Returns(vec![RuntimeRep::LiftedRef]),
        };
        wire.signatures.push(Signature {
            arguments: vec![],
            results: ResultContract::Returns(vec![RuntimeRep::LiftedRef]),
        });
        wire.globals = vec![GlobalDecl {
            identity: identity.clone(),
            rep: RuntimeRep::LiftedRef,
            entry_signature: None,
            required_evaluated: false,
            required_generation: None,
        }];
        wire.expressions.nodes[0] = ExprFrame::Enter {
            callee: Atom::Ref(ValueRef::Global(GlobalId(0))),
            signature: SignatureId(1),
        };
        let Group::NonRecursive(top) = &mut wire.bindings[0] else {
            unreachable!()
        };
        top.binding.rhs = HeapRhs::Function {
            signature: SignatureId(0),
            parameters: vec![],
            captures: vec![],
            body: 0,
        };
        let prepared = testing::prepare(wire).expect("x2b enter consumer fixture");
        let mut imports = MachineImports::default();
        imports.values.insert(
            identity.clone(),
            ImportedValue {
                identity,
                rep: RuntimeRep::LiftedRef,
                entry_signature: None,
                evaluated: false,
                generation: 0,
            },
        );
        link_program(prepared, &imports).expect("x2b enter consumer fixture links")
    }

    /// X2b: forcing a foreign, still-UNEVALUATED thunk import through a
    /// generated `Enter` reaches the owning program's own entry code via
    /// `prepared_resolve_enter` (the enter-side half of X2, mirroring
    /// `prepared_resolve_call` on the call side). A's thunk is imported
    /// with `required_evaluated: false` (install never forces it -- the
    /// handle comes from `retain_top`, which reads the top-table slot
    /// without running anything), so B's `Enter` genuinely forces A's body,
    /// with B's frame live, while A allocates under a shared tiny nursery.
    /// A's own later entry then observes the SAME settled (memoized) cell.
    #[test]
    fn x2_b_forces_a_thunk_import_through_the_owning_programs_enter() {
        let (mut machine, program_a) = PreparedMachine::new(
            x2b_thunk_producer_program(),
            PreparedMachineOptions { nursery_bytes: 128 },
        )
        .expect("A installs");

        let handle_a = machine
            .retain_top(program_a, ValueId(0))
            .expect("A's own unforced thunk top can be retained without running anything");
        let mut imports = ImportBindings::new();
        imports.insert(x2b_thunk_producer_identity(), handle_a);
        let program_b = install_linked(
            &mut machine,
            &x2b_enter_consumer_program(x2b_thunk_producer_identity()),
            imports,
        )
        .expect(
            "B installs, importing A's still-unforced thunk as a non-evaluated-required global",
        );

        let call = PreparedCallOptions {
            observation_budget: RunOptions::default().observation_budget,
            collect_before_observation: false,
        };
        let called = machine
            .run_entry_retained(program_b, ValueId(0), &[], call, RealmId::ROOT)
            .expect(
                "B's generated Enter forces A's foreign thunk through prepared_enter's \
                 cross-program resolve fallback -- A's own code runs, with B's frame live, \
                 until the thunk settles",
            );
        assert!(
            called.collections >= 1,
            "A's 32 allocations, forced as B's entered callee, must force a collection under \
             the tiny shared nursery while B's calling frame is live"
        );
        let [PreparedResult::Managed(result)] = called.values.as_slice() else {
            panic!("the forced import's result must be retained as one managed value");
        };
        let PreparedOuter::Constructor {
            identity: result_identity,
            ..
        } = machine
            .inspect_outer(*result, RealmId::ROOT)
            .expect("the forced result inspects through the machine-wide descriptor union");
        assert_eq!(
            result_identity,
            tidepool_repr::DataConId(995),
            "B observes A's freshly constructed Ready value"
        );

        // A's own entry, run directly, now sees the SAME memoized value -- no
        // fresh allocation, no second forcing, just the settled cell B's
        // cross-program Enter updated in place.
        let after_a = machine
            .run_entry_retained(program_a, ValueId(0), &[], call, RealmId::ROOT)
            .expect("A's own entry reads its now-memoized thunk");
        let [PreparedResult::Managed(via_a)] = after_a.values.as_slice() else {
            panic!("A must return one managed constructor");
        };
        assert_eq!(
            machine.handle_current_pointer(*result),
            machine.handle_current_pointer(*via_a),
            "identity: A's own re-entry resolves to the exact object B's cross-program Enter \
             forced"
        );

        assert!(machine.release(handle_a));
        assert!(machine.release(*result));
        assert!(machine.release(*via_a));
        assert_eq!(machine.handle_count(), 0);
        assert_eq!(machine.disposition(), MachineDisposition::Reusable);
    }

    // ---- S3: global lowering, per-global admission, import bindings ------

    fn s3_field_producer_identity() -> SymbolIdentity {
        testing::identity("S3Import", "producer")
    }

    /// A's producer for S3 tests (1) and (3): a memoized CAF returning
    /// `Field(99)`, one strict `Int(64)` field.
    fn s3_field_producer_program() -> CompiledProgram {
        let mut wire = testing::wire_program();
        wire.signatures[0].results = ResultContract::Returns(vec![RuntimeRep::LiftedRef]);
        wire.constructors.push(ConstructorDecl {
            identity: tidepool_repr::execution_schema::testing::constructor_identity(
                testing::identity("S3Import", "Field"),
                testing::identity("S3Import", "Field"),
            ),
            host_id: tidepool_repr::DataConId(960),
            result_rep: RuntimeRep::LiftedRef,
            tag: 1,
            family_size: 1,
            field_reps: vec![RuntimeRep::Int(64)],
            strict_fields: vec![true],
            layout: CheckedLayout {
                fields: vec![FieldLayout {
                    rep: RuntimeRep::Int(64),
                    offset: 0,
                }],
                alignment: 8,
                payload_size: 8,
                root_mask: vec![false],
            },
        });
        wire.expressions.nodes[0] = ExprFrame::Construct {
            constructor: ConstructorId(0),
            fields: vec![Atom::Scalar(ScalarLiteral::Int {
                bits: 64,
                bytes: 99_i64.to_be_bytes().to_vec(),
            })],
        };
        let Group::NonRecursive(top) = &mut wire.bindings[0] else {
            unreachable!()
        };
        top.identity = s3_field_producer_identity();
        top.binding.rhs = HeapRhs::Thunk {
            signature: SignatureId(0),
            update: UpdatePolicy::Memoize,
            captures: vec![],
            body: 0,
        };
        let prepared = testing::prepare(wire).expect("s3 field producer fixture");
        let linked = link_program(prepared, &MachineImports::default())
            .expect("s3 field producer fixture links");
        CompiledProgram::compile(&linked).expect("s3 field producer fixture compiles")
    }

    /// B: declares one global of `identity`/`rep`/`required_evaluated` and
    /// its entry does nothing but read and return it -- shared by S3 tests
    /// (1) and (3). Linking is checked against a `MachineImports` snapshot
    /// that mirrors the declaration exactly (identity/rep/evaluatedness
    /// agreement is `link_program`'s job, proven once here; the machine-level
    /// `install_program` re-verification under test is a separate, later
    /// check against the REAL live handle).
    fn s3_import_consumer_program(
        identity: SymbolIdentity,
        rep: RuntimeRep,
        required_evaluated: bool,
    ) -> tidepool_repr::execution_schema::LinkedProgram {
        let mut wire = testing::wire_program();
        wire.signatures[0] = Signature {
            arguments: vec![],
            results: ResultContract::Returns(vec![rep]),
        };
        wire.globals = vec![GlobalDecl {
            identity: identity.clone(),
            rep,
            entry_signature: None,
            required_evaluated,
            required_generation: None,
        }];
        wire.expressions.nodes[0] =
            ExprFrame::Return(vec![Atom::Ref(ValueRef::Global(GlobalId(0)))]);
        let Group::NonRecursive(top) = &mut wire.bindings[0] else {
            unreachable!()
        };
        top.binding.rhs = HeapRhs::Function {
            signature: SignatureId(0),
            parameters: vec![],
            captures: vec![],
            body: 0,
        };
        let prepared = testing::prepare(wire).expect("s3 import consumer fixture");
        let mut imports = MachineImports::default();
        imports.values.insert(
            identity.clone(),
            ImportedValue {
                identity,
                rep,
                entry_signature: None,
                evaluated: required_evaluated,
                generation: 0,
            },
        );
        link_program(prepared, &imports).expect("s3 import consumer fixture links")
    }

    #[test]
    fn s3_test1_imported_constructor_field_reads_correctly_before_and_after_collections_both_sides()
    {
        let (mut machine, program_a) = PreparedMachine::new(
            s3_field_producer_program(),
            PreparedMachineOptions {
                nursery_bytes: RunOptions::default().nursery_bytes,
            },
        )
        .expect("A installs");
        let call = PreparedCallOptions {
            observation_budget: RunOptions::default().observation_budget,
            collect_before_observation: false,
        };
        let produced = machine
            .run_entry_retained(program_a, ValueId(0), &[], call, RealmId::ROOT)
            .expect("A produces its retained Field(99)");
        let [PreparedResult::Managed(handle_a)] = produced.values.as_slice() else {
            panic!("A must return one managed constructor");
        };
        let mut imports = ImportBindings::new();
        imports.insert(s3_field_producer_identity(), *handle_a);
        let program_b = install_linked(
            &mut machine,
            &s3_import_consumer_program(s3_field_producer_identity(), RuntimeRep::LiftedRef, true),
            imports,
        )
        .expect("B installs, importing A's Field as a required-evaluated global");

        let before = machine
            .run_entry_retained(program_b, ValueId(0), &[], call, RealmId::ROOT)
            .expect("B reads its import slot and returns the same handle");
        let [PreparedResult::Managed(handle_b_before)] = before.values.as_slice() else {
            panic!("B must retain the imported handle");
        };
        assert_eq!(
            machine.handle_current_pointer(*handle_a),
            machine.handle_current_pointer(*handle_b_before),
            "identity, not a copy: B's import slot resolves to A's own object"
        );
        assert!(
            machine.import_slot_is_registered_root(program_b, &s3_field_producer_identity()),
            "B's import slot must be registered as its own independent persistent root"
        );
        let PreparedOuter::Constructor {
            identity: field_identity,
            fields: field_fields,
        } = machine
            .inspect_outer(*handle_b_before, RealmId::ROOT)
            .expect("B's imported handle inspects through the machine-wide descriptor union");
        assert_eq!(field_identity, tidepool_repr::DataConId(960));
        let [PreparedResult::Scalar(field_value)] = field_fields.as_slice() else {
            panic!("Field must have exactly one scalar field");
        };
        assert_eq!(*field_value, 99);

        let before_pointer = machine
            .handle_current_pointer(*handle_b_before)
            .expect("B's handle is live");

        // Force real collections on both sides -- A's own entry (already
        // memoized, so this is a harness-driven collection, not one A's own
        // code triggers) and then B's -- and re-read the import through B's
        // OWN generated code again. `handle_a`/`handle_b_before` were minted
        // through `retain_prepared`, which promotes into old space; old
        // space here is compacted only on an explicit major pass this
        // machine never runs, so the object's address is expected to stay
        // put (an equality check, matching `t1_managed_argument_crosses_
        // installed_programs_with_identity_preserved`'s own established
        // pattern for a retained value) -- the mutation this proves against
        // is caught directly by `import_slot_is_registered_root` above and
        // again below, not by relocation.
        let collect = PreparedCallOptions {
            collect_before_observation: true,
            ..call
        };
        let after_a = machine
            .run_entry_retained(program_a, ValueId(0), &[], collect, RealmId::ROOT)
            .expect("A's own entry still runs and forces a collection");
        let [PreparedResult::Managed(handle_a_after)] = after_a.values.as_slice() else {
            panic!("A must still return one managed constructor");
        };
        let after = machine
            .run_entry_retained(program_b, ValueId(0), &[], collect, RealmId::ROOT)
            .expect("B's own entry still runs and forces a collection");
        let [PreparedResult::Managed(handle_b_after)] = after.values.as_slice() else {
            panic!("B must still retain the imported handle");
        };
        let after_pointer = machine
            .handle_current_pointer(*handle_b_after)
            .expect("B's post-collection handle is live");
        assert_eq!(
            before_pointer, after_pointer,
            "a retained value's own root slot is stable across a minor collection"
        );
        assert_eq!(
            machine.handle_current_pointer(*handle_a_after),
            Some(after_pointer),
            "B's import slot still resolves to A's own object after both collections"
        );
        assert!(
            machine.import_slot_is_registered_root(program_b, &s3_field_producer_identity()),
            "B's import slot root registration survives a forced collection on both sides"
        );
        let PreparedOuter::Constructor {
            identity: field_identity_after,
            fields: field_fields_after,
        } = machine
            .inspect_outer(*handle_b_after, RealmId::ROOT)
            .expect("B's re-read handle still classifies correctly after collection");
        assert_eq!(field_identity_after, tidepool_repr::DataConId(960));
        let [PreparedResult::Scalar(field_value_after)] = field_fields_after.as_slice() else {
            panic!("Field must still have exactly one scalar field");
        };
        assert_eq!(*field_value_after, 99);

        assert!(machine.release(*handle_a));
        assert!(machine.release(*handle_b_before));
        assert!(machine.release(*handle_a_after));
        assert!(machine.release(*handle_b_after));
        assert_eq!(machine.handle_count(), 0);
        assert_eq!(machine.disposition(), MachineDisposition::Reusable);
    }

    /// A generated algebraic `Case` over an imported `Field(99)`.
    fn s3_field_case_consumer_program() -> tidepool_repr::execution_schema::LinkedProgram {
        let mut wire = testing::wire_program();
        wire.signatures[0] = Signature {
            arguments: vec![],
            results: ResultContract::Returns(vec![RuntimeRep::Int(64)]),
        };
        wire.globals = vec![GlobalDecl {
            identity: s3_field_producer_identity(),
            rep: RuntimeRep::LiftedRef,
            entry_signature: None,
            required_evaluated: true,
            required_generation: None,
        }];
        wire.constructors.push(ConstructorDecl {
            identity: tidepool_repr::execution_schema::testing::constructor_identity(
                testing::identity("S3Import", "Field"),
                testing::identity("S3Import", "Field"),
            ),
            host_id: tidepool_repr::DataConId(960),
            result_rep: RuntimeRep::LiftedRef,
            tag: 1,
            family_size: 1,
            field_reps: vec![RuntimeRep::Int(64)],
            strict_fields: vec![true],
            layout: CheckedLayout {
                fields: vec![FieldLayout {
                    rep: RuntimeRep::Int(64),
                    offset: 0,
                }],
                alignment: 8,
                payload_size: 8,
                root_mask: vec![false],
            },
        });
        wire.expressions.nodes = vec![
            ExprFrame::Return(vec![Atom::Ref(ValueRef::Global(GlobalId(0)))]),
            ExprFrame::Return(vec![Atom::Ref(ValueRef::Local(ValueId(50)))]),
            ExprFrame::Case {
                scrutinee: 0,
                binder: ValueId(49),
                scrutinee_results: ResultContract::Returns(vec![RuntimeRep::LiftedRef]),
                kind: CaseKind::Algebraic(tidepool_repr::execution_schema::testing::type_identity(
                    testing::identity("S3Import", "Field"),
                )),
                alternatives: vec![Alternative {
                    pattern: AlternativePattern::Constructor(ConstructorId(0)),
                    binders: vec![ValueId(50)],
                    body: 1,
                }],
            },
        ];
        let Group::NonRecursive(top) = &mut wire.bindings[0] else {
            unreachable!()
        };
        top.binding.rhs = HeapRhs::Function {
            signature: SignatureId(0),
            parameters: vec![],
            captures: vec![],
            body: 2,
        };
        let prepared = testing::prepare(wire).expect("case-dispatch consumer fixture");
        let mut machine_imports = MachineImports::default();
        machine_imports.values.insert(
            s3_field_producer_identity(),
            ImportedValue {
                identity: s3_field_producer_identity(),
                rep: RuntimeRep::LiftedRef,
                entry_signature: None,
                evaluated: true,
                generation: 0,
            },
        );
        let linked =
            link_program(prepared, &machine_imports).expect("case-dispatch consumer fixture links");
        linked
    }

    #[test]
    fn x1_generated_case_reads_a_foreign_constructor_through_the_interned_descriptor() {
        let (mut machine, program_a) = PreparedMachine::new(
            s3_field_producer_program(),
            PreparedMachineOptions {
                nursery_bytes: RunOptions::default().nursery_bytes,
            },
        )
        .expect("A installs");
        let call = PreparedCallOptions {
            observation_budget: RunOptions::default().observation_budget,
            collect_before_observation: false,
        };
        let produced = machine
            .run_entry_retained(program_a, ValueId(0), &[], call, RealmId::ROOT)
            .expect("A produces its retained Field(99)");
        let [PreparedResult::Managed(handle_a)] = produced.values.as_slice() else {
            panic!("A must return one managed constructor");
        };
        let mut imports = ImportBindings::new();
        imports.insert(s3_field_producer_identity(), *handle_a);

        // B declares the same logical Field and cases on A's imported cell.
        let linked = s3_field_case_consumer_program();
        let compiled = machine
            .compile_for_install(&linked)
            .expect("case-dispatch consumer fixture compiles against the machine's interner");
        let program_b = machine
            .install_program(compiled, imports)
            .expect("B installs, importing A's Field");

        let result = machine
            .run_entry(program_b, ValueId(0), &[], call, RealmId::ROOT)
            .expect("B's generated Case recognises A's Field cell through the shared descriptor");
        assert!(matches!(
            result.values.as_slice(),
            [tidepool_bridge::HaskellValue::Lit(
                tidepool_repr::Literal::LitInt(99)
            )]
        ));
        assert_eq!(machine.disposition(), MachineDisposition::Reusable);
        assert!(machine.release(*handle_a));
    }

    #[test]
    fn shared_case_code_recognises_a_constructor_from_an_independent_machine() {
        let options = PreparedMachineOptions {
            nursery_bytes: RunOptions::default().nursery_bytes,
        };
        let (mut compiler_machine, _) = PreparedMachine::new(s3_field_producer_program(), options)
            .expect("compiler machine installs its producer");
        let linked = s3_field_case_consumer_program();
        let shared_code = Arc::new(
            compiler_machine
                .compile_for_install(&linked)
                .expect("consumer compiles against the first interner"),
        );

        let (mut receiving_machine, producer) =
            PreparedMachine::new(s3_field_producer_program(), options)
                .expect("receiver independently installs its producer");
        let call = PreparedCallOptions {
            observation_budget: RunOptions::default().observation_budget,
            collect_before_observation: false,
        };
        let produced = receiving_machine
            .run_entry_retained(producer, ValueId(0), &[], call, RealmId::ROOT)
            .expect("receiver produces Field(99)");
        let [PreparedResult::Managed(handle)] = produced.values.as_slice() else {
            panic!("producer must return a managed constructor");
        };
        let mut imports = ImportBindings::new();
        imports.insert(s3_field_producer_identity(), *handle);
        let consumer = receiving_machine
            .install_shared(shared_code, imports)
            .expect("receiver installs the shared consumer code");
        let result = receiving_machine
            .run_entry(consumer, ValueId(0), &[], call, RealmId::ROOT)
            .expect("generated Case recognises the receiver's constructor");
        assert!(matches!(
            result.values.as_slice(),
            [tidepool_bridge::HaskellValue::Lit(
                tidepool_repr::Literal::LitInt(99)
            )]
        ));
        assert!(receiving_machine.release(*handle));
    }

    /// A case that has no alternative for an intact constructor fails its own
    /// call with a reusable `CaseMiss`; the machine keeps running programs.
    #[test]
    fn case_miss_on_an_intact_constructor_leaves_the_machine_reusable() {
        let (mut machine, program_a) = PreparedMachine::new(
            s3_field_producer_program(),
            PreparedMachineOptions {
                nursery_bytes: RunOptions::default().nursery_bytes,
            },
        )
        .expect("A installs");
        let call = PreparedCallOptions {
            observation_budget: RunOptions::default().observation_budget,
            collect_before_observation: false,
        };
        let produced = machine
            .run_entry_retained(program_a, ValueId(0), &[], call, RealmId::ROOT)
            .expect("A produces its retained Field(99)");
        let [PreparedResult::Managed(handle_a)] = produced.values.as_slice() else {
            panic!("A must return one managed constructor");
        };
        let mut imports = ImportBindings::new();
        imports.insert(s3_field_producer_identity(), *handle_a);

        let mut wire = testing::wire_program();
        wire.signatures[0] = Signature {
            arguments: vec![],
            results: ResultContract::Returns(vec![RuntimeRep::Int(64)]),
        };
        wire.globals = vec![GlobalDecl {
            identity: s3_field_producer_identity(),
            rep: RuntimeRep::LiftedRef,
            entry_signature: None,
            required_evaluated: true,
            required_generation: None,
        }];
        wire.expressions.nodes = vec![
            ExprFrame::Return(vec![Atom::Ref(ValueRef::Global(GlobalId(0)))]),
            ExprFrame::Case {
                scrutinee: 0,
                binder: ValueId(49),
                scrutinee_results: ResultContract::Returns(vec![RuntimeRep::LiftedRef]),
                kind: CaseKind::Algebraic(tidepool_repr::execution_schema::testing::type_identity(
                    testing::identity("S3Import", "Field"),
                )),
                alternatives: vec![],
            },
        ];
        let Group::NonRecursive(top) = &mut wire.bindings[0] else {
            unreachable!()
        };
        top.binding.rhs = HeapRhs::Function {
            signature: SignatureId(0),
            parameters: vec![],
            captures: vec![],
            body: 1,
        };
        let prepared = testing::prepare(wire).expect("case-miss consumer fixture");
        let mut machine_imports = MachineImports::default();
        machine_imports.values.insert(
            s3_field_producer_identity(),
            ImportedValue {
                identity: s3_field_producer_identity(),
                rep: RuntimeRep::LiftedRef,
                entry_signature: None,
                evaluated: true,
                generation: 0,
            },
        );
        let linked =
            link_program(prepared, &machine_imports).expect("case-miss consumer fixture links");
        let compiled = machine
            .compile_for_install(&linked)
            .expect("case-miss consumer fixture compiles");
        let program_b = machine
            .install_program(compiled, imports)
            .expect("B installs, importing A's Field");

        let error = match machine.run_entry(program_b, ValueId(0), &[], call, RealmId::ROOT) {
            Err(error) => error,
            Ok(_) => panic!("a case with no alternative for Field cannot succeed"),
        };
        match error {
            ExecutionError::Runtime(failure) => {
                assert!(
                    matches!(
                        failure.cause,
                        RuntimeError::CaseMiss {
                            constructor: tidepool_repr::DataConId(960),
                            ..
                        }
                    ),
                    "{failure:?}"
                );
                assert_eq!(failure.disposition, MachineDisposition::Reusable);
            }
            other => panic!("expected a runtime case miss, got {other:?}"),
        }
        assert_eq!(machine.disposition(), MachineDisposition::Reusable);
        machine
            .run_entry_retained(program_a, ValueId(0), &[], call, RealmId::ROOT)
            .expect("the machine still runs programs after a case miss");
        assert!(machine.release(*handle_a));
    }

    /// X1: the same identity declared differently by a later program is a
    /// typed refusal at compile, not a silently aliased descriptor.
    #[test]
    fn x1_conflicting_constructor_declaration_is_a_typed_compile_error() {
        let (mut machine, _program_a) = PreparedMachine::new(
            s3_field_producer_program(),
            PreparedMachineOptions {
                nursery_bytes: RunOptions::default().nursery_bytes,
            },
        )
        .expect("A installs");
        // Same identity `S3Import.Field`, but declared with no fields.
        let mut wire = testing::wire_program();
        wire.signatures[0].results = ResultContract::Returns(vec![RuntimeRep::LiftedRef]);
        wire.constructors.push(ConstructorDecl {
            identity: tidepool_repr::execution_schema::testing::constructor_identity(
                testing::identity("S3Import", "Field"),
                testing::identity("S3Import", "Field"),
            ),
            host_id: tidepool_repr::DataConId(960),
            result_rep: RuntimeRep::LiftedRef,
            tag: 1,
            family_size: 1,
            field_reps: vec![],
            strict_fields: vec![],
            layout: CheckedLayout {
                fields: vec![],
                alignment: 1,
                payload_size: 0,
                root_mask: vec![],
            },
        });
        wire.expressions.nodes[0] = ExprFrame::Construct {
            constructor: ConstructorId(0),
            fields: vec![],
        };
        let Group::NonRecursive(top) = &mut wire.bindings[0] else {
            unreachable!()
        };
        top.binding.rhs = HeapRhs::Thunk {
            signature: SignatureId(0),
            update: UpdatePolicy::Memoize,
            captures: vec![],
            body: 0,
        };
        let prepared = testing::prepare(wire).expect("conflicting fixture");
        let linked =
            link_program(prepared, &MachineImports::default()).expect("conflicting fixture links");
        match machine.compile_for_install(&linked) {
            Err(super::super::CompileError::DescriptorShape { identity, .. })
                if *identity
                    == testing::constructor_identity(
                        testing::identity("S3Import", "Field"),
                        testing::identity("S3Import", "Field"),
                    ) => {}
            Err(other) => panic!("expected DescriptorShape, got {other:?}"),
            Ok(_) => panic!("a differently-declared Field must not compile against A's interner"),
        }
        assert_eq!(machine.disposition(), MachineDisposition::Reusable);
    }

    /// Two compiles may be outstanding at once: each owns its root block, so
    /// both install, as distinct programs. (A compile that minted a
    /// descriptor another install has since minted differently is still
    /// refused, by the interner's identity check at install, never by a slot
    /// reservation.)
    #[test]
    fn two_outstanding_compiles_both_install_on_their_own_root_blocks() {
        let (mut machine, _program_a) = PreparedMachine::new(
            s3_field_producer_program(),
            PreparedMachineOptions {
                nursery_bytes: RunOptions::default().nursery_bytes,
            },
        )
        .expect("A installs");
        let linked = || {
            let mut wire = testing::wire_program();
            wire.signatures[0].results = ResultContract::Returns(vec![RuntimeRep::LiftedRef]);
            wire.constructors.push(ConstructorDecl {
                identity: tidepool_repr::execution_schema::testing::constructor_identity(
                    testing::identity("StaleReservation", "Unit"),
                    testing::identity("StaleReservation", "Unit"),
                ),
                host_id: tidepool_repr::DataConId(961),
                result_rep: RuntimeRep::LiftedRef,
                tag: 1,
                family_size: 1,
                field_reps: vec![],
                strict_fields: vec![],
                layout: CheckedLayout {
                    fields: vec![],
                    alignment: 1,
                    payload_size: 0,
                    root_mask: vec![],
                },
            });
            wire.expressions.nodes[0] = ExprFrame::Construct {
                constructor: ConstructorId(0),
                fields: vec![],
            };
            let Group::NonRecursive(top) = &mut wire.bindings[0] else {
                unreachable!()
            };
            top.binding.rhs = HeapRhs::Thunk {
                signature: SignatureId(0),
                update: UpdatePolicy::Memoize,
                captures: vec![],
                body: 0,
            };
            let prepared = testing::prepare(wire).expect("reservation fixture");
            link_program(prepared, &MachineImports::default()).expect("reservation fixture links")
        };
        let first = machine
            .compile_for_install(&linked())
            .expect("first outstanding compile");
        let second = machine
            .compile_for_install(&linked())
            .expect("second outstanding compile");
        let first = machine
            .install_program(first, ImportBindings::new())
            .expect("the first outstanding compile installs");
        let second = machine
            .install_program(second, ImportBindings::new())
            .expect("the second outstanding compile installs on its own root block");
        assert_ne!(first, second, "every install mints a fresh program id");
        assert_eq!(machine.disposition(), MachineDisposition::Reusable);
    }

    #[test]
    fn same_code_installs_twice_with_distinct_imports_and_instances() {
        let producer_code = Arc::new(s3_field_producer_program());
        let (mut machine, first_producer) = PreparedMachine::new_shared(
            Arc::clone(&producer_code),
            PreparedMachineOptions {
                nursery_bytes: RunOptions::default().nursery_bytes,
            },
        )
        .expect("first producer installs");
        let second_producer = machine
            .install_shared(producer_code, ImportBindings::new())
            .expect("same producer code installs again");
        let call = PreparedCallOptions {
            observation_budget: RunOptions::default().observation_budget,
            collect_before_observation: false,
        };
        let first = machine
            .run_entry_retained(first_producer, ValueId(0), &[], call, RealmId::ROOT)
            .expect("first producer runs");
        let second = machine
            .run_entry_retained(second_producer, ValueId(0), &[], call, RealmId::ROOT)
            .expect("second producer runs");
        let ([PreparedResult::Managed(first_handle)], [PreparedResult::Managed(second_handle)]) =
            (first.values.as_slice(), second.values.as_slice())
        else {
            panic!("producers must each return a managed value");
        };
        assert_ne!(
            machine.handle_current_pointer(*first_handle),
            machine.handle_current_pointer(*second_handle)
        );

        let linked =
            s3_import_consumer_program(s3_field_producer_identity(), RuntimeRep::LiftedRef, true);
        let consumer_code = Arc::new(CompiledProgram::compile(&linked).expect("consumer compiles"));
        let mut first_imports = ImportBindings::new();
        first_imports.insert(s3_field_producer_identity(), *first_handle);
        let first_consumer = machine
            .install_shared(Arc::clone(&consumer_code), first_imports)
            .expect("first consumer installs");
        let mut second_imports = ImportBindings::new();
        second_imports.insert(s3_field_producer_identity(), *second_handle);
        let second_consumer = machine
            .install_shared(consumer_code, second_imports)
            .expect("same consumer code installs with another import");
        let first_install = &machine.programs.retained[&first_consumer];
        let second_install = &machine.programs.retained[&second_consumer];
        assert!(!Arc::ptr_eq(
            &first_install.instance,
            &second_install.instance
        ));
        assert_ne!(
            first_install.environment.as_ref() as *const InstallationEnvironment,
            second_install.environment.as_ref() as *const InstallationEnvironment
        );
        assert_ne!(
            first_install.instance.descriptor_words,
            second_install.instance.descriptor_words
        );
        for (id, expected) in [
            (first_consumer, *first_handle),
            (second_consumer, *second_handle),
        ] {
            let result = machine
                .run_entry_retained(id, ValueId(0), &[], call, RealmId::ROOT)
                .expect("consumer reads its own import");
            let [PreparedResult::Managed(actual)] = result.values.as_slice() else {
                panic!("consumer must return its import");
            };
            assert_eq!(
                machine.handle_current_pointer(*actual),
                machine.handle_current_pointer(expected)
            );
            assert!(machine.release(*actual));
        }
    }

    fn s3_closure_producer_identity() -> SymbolIdentity {
        testing::identity("S3ImportClosure", "producer")
    }

    /// A's producer for S3 test (2): a memoized CAF that returns `f`, a
    /// distinct zero-argument top-level closure, directly (no wrapping
    /// constructor). `f`'s own body is never reached by this test (S2's T2
    /// finding: no cross-program apply primitive exists this wave) so its
    /// exact contents do not matter; it stays trivial.
    fn s3_closure_producer_program() -> CompiledProgram {
        let mut wire = testing::wire_program();
        wire.signatures[0].results = ResultContract::Returns(vec![RuntimeRep::LiftedRef]);
        wire.signatures.push(Signature {
            arguments: vec![],
            results: ResultContract::Returns(vec![RuntimeRep::Int(64)]),
        });
        wire.expressions.nodes[0] = ExprFrame::Return(vec![Atom::Ref(ValueRef::Local(ValueId(1)))]);
        wire.expressions
            .nodes
            .push(ExprFrame::Return(vec![Atom::Scalar(ScalarLiteral::Int {
                bits: 64,
                bytes: 7_i64.to_be_bytes().to_vec(),
            })]));
        let Group::NonRecursive(top) = &mut wire.bindings[0] else {
            unreachable!()
        };
        top.identity = s3_closure_producer_identity();
        top.binding.rhs = HeapRhs::Thunk {
            signature: SignatureId(0),
            update: UpdatePolicy::Memoize,
            captures: vec![],
            body: 0,
        };
        wire.bindings.push(Group::NonRecursive(TopBinding {
            identity: testing::identity("S3ImportClosure", "f"),
            binding: HeapBinding {
                id: ValueId(1),
                rhs: HeapRhs::Function {
                    signature: SignatureId(1),
                    parameters: vec![],
                    captures: vec![],
                    body: 1,
                },
            },
        }));
        let prepared = testing::prepare(wire).expect("s3 closure producer fixture");
        let linked = link_program(prepared, &MachineImports::default())
            .expect("s3 closure producer fixture links");
        CompiledProgram::compile(&linked).expect("s3 closure producer fixture compiles")
    }

    /// B for S3 test (2): imports `identity` as a global it never enters or
    /// calls, allocating 32 throwaway constructors under a tiny nursery
    /// (forcing a real collection FROM WITHIN this same call, before the
    /// final read of the import slot) before reading and returning it.
    fn s3_closure_import_holder_program(
        identity: SymbolIdentity,
    ) -> tidepool_repr::execution_schema::LinkedProgram {
        let mut wire = testing::wire_program();
        wire.signatures[0] = Signature {
            arguments: vec![],
            results: ResultContract::Returns(vec![RuntimeRep::LiftedRef]),
        };
        wire.globals = vec![GlobalDecl {
            identity: identity.clone(),
            rep: RuntimeRep::LiftedRef,
            entry_signature: None,
            required_evaluated: false,
            required_generation: None,
        }];
        wire.constructors.push(ConstructorDecl {
            identity: tidepool_repr::execution_schema::testing::constructor_identity(
                testing::identity("S3ImportClosure", "Filler"),
                testing::identity("S3ImportClosure", "Filler"),
            ),
            host_id: tidepool_repr::DataConId(970),
            result_rep: RuntimeRep::LiftedRef,
            tag: 1,
            family_size: 1,
            field_reps: vec![],
            strict_fields: vec![],
            layout: CheckedLayout {
                fields: vec![],
                alignment: 1,
                payload_size: 0,
                root_mask: vec![],
            },
        });
        wire.expressions.nodes[0] =
            ExprFrame::Return(vec![Atom::Ref(ValueRef::Global(GlobalId(0)))]);
        let mut body = 0;
        for id in 0..32 {
            wire.expressions.nodes.push(ExprFrame::Let {
                bindings: Group::NonRecursive(HeapBinding {
                    id: ValueId(100 + id),
                    rhs: HeapRhs::Constructor {
                        constructor: ConstructorId(0),
                        fields: vec![],
                    },
                }),
                body,
            });
            body = wire.expressions.nodes.len() - 1;
        }
        let Group::NonRecursive(top) = &mut wire.bindings[0] else {
            unreachable!()
        };
        top.binding.rhs = HeapRhs::Function {
            signature: SignatureId(0),
            parameters: vec![],
            captures: vec![],
            body,
        };
        let prepared = testing::prepare(wire).expect("s3 closure import holder fixture");
        let mut imports = MachineImports::default();
        imports.values.insert(
            identity.clone(),
            ImportedValue {
                identity,
                rep: RuntimeRep::LiftedRef,
                entry_signature: None,
                evaluated: false,
                generation: 0,
            },
        );
        link_program(prepared, &imports).expect("s3 closure import holder fixture links")
    }

    /// S3 test (2): A produces a closure (function-shaped object, not data).
    /// B imports it as a global and holds it live -- reads/stores the
    /// handle -- but NEVER enters or calls it (S2's T2 finding: no
    /// cross-program apply primitive exists this wave). B allocates enough
    /// on its own side, under a tiny nursery, to force a collection FROM
    /// WITHIN its own generated code before it finishes reading the import;
    /// a further collection is forced on A's side too. The imported
    /// closure's slot still resolves to valid, correctly-relocated memory on
    /// both sides, and its descriptor/header still classifies as Callable
    /// (not Constructor) through the machine-wide descriptor union.
    #[test]
    fn s3_test2_imported_closure_held_live_never_entered_survives_collections_both_sides() {
        let (mut machine, program_a) = PreparedMachine::new(
            s3_closure_producer_program(),
            PreparedMachineOptions { nursery_bytes: 64 },
        )
        .expect("A installs");
        let call = PreparedCallOptions {
            observation_budget: RunOptions::default().observation_budget,
            collect_before_observation: false,
        };
        let produced = machine
            .run_entry_retained(program_a, ValueId(0), &[], call, RealmId::ROOT)
            .expect("A produces its retained closure f");
        let [PreparedResult::Managed(handle_f)] = produced.values.as_slice() else {
            panic!("A must return one managed closure");
        };
        let mut imports = ImportBindings::new();
        imports.insert(s3_closure_producer_identity(), *handle_f);
        let program_b = install_linked(
            &mut machine,
            &s3_closure_import_holder_program(s3_closure_producer_identity()),
            imports,
        )
        .expect("B installs, importing A's closure as a non-evaluated-required global");

        let before = machine
            .run_entry_retained(
                program_b,
                ValueId(0),
                &[],
                call,
                RealmId::ROOT,
            )
            .expect("B's own 32 allocations under a tiny nursery force a collection, then it reads the import");
        assert!(
            before.collections >= 1,
            "B's 32 throwaway allocations in a tiny nursery must force at least one collection \
             BEFORE B's own generated code finally reads the import slot"
        );
        let [PreparedResult::Managed(handle_f_via_b_before)] = before.values.as_slice() else {
            panic!("B must retain the imported handle");
        };
        assert_eq!(
            machine.handle_current_pointer(*handle_f),
            machine.handle_current_pointer(*handle_f_via_b_before),
            "identity, not a copy: B's import slot resolves to A's own closure object"
        );
        assert!(
            machine.import_slot_is_registered_root(program_b, &s3_closure_producer_identity()),
            "B's import slot must be registered as its own independent persistent root"
        );
        match machine.inspect_outer(*handle_f_via_b_before, RealmId::ROOT) {
            Err(ExecutionError::Observation(super::super::ObservationFailure::Unobservable(
                kind,
            ))) => {
                assert_eq!(
                    kind,
                    tidepool_heap::execution_descriptor::ObjectKind::Function,
                    "the imported value must still classify as a callable Function, never entered"
                );
            }
            other => panic!(
                "inspecting a callable-shaped import as a constructor must be the typed \
                 Unobservable(Function) refusal, never a value and never a different failure: {other:?}"
            ),
        }

        let before_pointer = machine
            .handle_current_pointer(*handle_f_via_b_before)
            .expect("B's handle is live");

        let collect = PreparedCallOptions {
            collect_before_observation: true,
            ..call
        };
        let after_a = machine
            .run_entry_retained(program_a, ValueId(0), &[], collect, RealmId::ROOT)
            .expect("A's own entry still runs and forces a further collection");
        let [PreparedResult::Managed(handle_f_after)] = after_a.values.as_slice() else {
            panic!("A must still return one managed closure");
        };
        let after = machine
            .run_entry_retained(program_b, ValueId(0), &[], collect, RealmId::ROOT)
            .expect("B's own entry still runs, allocates, and forces another collection");
        assert!(after.collections >= 1);
        let [PreparedResult::Managed(handle_f_via_b_after)] = after.values.as_slice() else {
            panic!("B must still retain the imported handle");
        };
        let after_pointer = machine
            .handle_current_pointer(*handle_f_via_b_after)
            .expect("B's post-collection handle is live");
        assert_eq!(
            before_pointer, after_pointer,
            "a retained value's own root slot is stable across a minor collection"
        );
        assert_eq!(
            machine.handle_current_pointer(*handle_f_after),
            Some(after_pointer),
            "B's import slot still resolves to A's own closure after both collections"
        );
        assert!(
            machine.import_slot_is_registered_root(program_b, &s3_closure_producer_identity()),
            "B's import slot root registration survives a forced collection on both sides"
        );
        match machine.inspect_outer(*handle_f_via_b_after, RealmId::ROOT) {
            Err(ExecutionError::Observation(super::super::ObservationFailure::Unobservable(
                kind,
            ))) => {
                assert_eq!(
                    kind,
                    tidepool_heap::execution_descriptor::ObjectKind::Function
                );
            }
            other => panic!(
                "the re-read handle must still classify as Callable after collection, not: {other:?}"
            ),
        }

        assert!(machine.release(*handle_f));
        assert!(machine.release(*handle_f_via_b_before));
        assert!(machine.release(*handle_f_after));
        assert!(machine.release(*handle_f_via_b_after));
        assert_eq!(machine.handle_count(), 0);
        assert_eq!(machine.disposition(), MachineDisposition::Reusable);
    }

    /// A function-typed import satisfies `required_evaluated`. The projection
    /// declares a re-entrant function global as evaluated
    /// (`ExecutionProjection.hs`, `importedEntry`: `LFReEntrant` -> `True`),
    /// so a retained function binding imported by a later program must
    /// install; only an unforced thunk fails the check (test 3 below).
    #[test]
    fn s3_test2b_imported_function_satisfies_required_evaluated() {
        let (mut machine, program_a) = PreparedMachine::new(
            s3_closure_producer_program(),
            PreparedMachineOptions {
                nursery_bytes: RunOptions::default().nursery_bytes,
            },
        )
        .expect("A installs");
        let call = PreparedCallOptions {
            observation_budget: RunOptions::default().observation_budget,
            collect_before_observation: false,
        };
        let produced = machine
            .run_entry_retained(program_a, ValueId(0), &[], call, RealmId::ROOT)
            .expect("A produces its retained closure f");
        let [PreparedResult::Managed(handle_f)] = produced.values.as_slice() else {
            panic!("A must return one managed closure");
        };
        let mut imports = ImportBindings::new();
        imports.insert(s3_closure_producer_identity(), *handle_f);
        let program_b = install_linked(
            &mut machine,
            &s3_import_consumer_program(
                s3_closure_producer_identity(),
                RuntimeRep::LiftedRef,
                true,
            ),
            imports,
        )
        .expect("a function object is in WHNF and satisfies required_evaluated");
        let read = machine
            .run_entry_retained(program_b, ValueId(0), &[], call, RealmId::ROOT)
            .expect("B reads its function import");
        let [PreparedResult::Managed(handle_f_via_b)] = read.values.as_slice() else {
            panic!("B must retain the imported function handle");
        };
        assert_eq!(
            machine.handle_current_pointer(*handle_f),
            machine.handle_current_pointer(*handle_f_via_b),
            "identity: B's import slot resolves to A's own function object"
        );
        assert!(machine.release(*handle_f));
        assert!(machine.release(*handle_f_via_b));
        assert_eq!(machine.handle_count(), 0);
        assert_eq!(machine.disposition(), MachineDisposition::Reusable);
    }

    /// `observe_handle` (the forcing bridge behind the session's `observe`
    /// call, and the request-payload read `park_suspension` runs while
    /// parking a suspension) does NOT refuse a bare function object the way
    /// `inspect_outer`/`inspect_constructor` do -- it bridges it as the
    /// reserved closure sentinel, matching Core's own tolerant bridge
    /// (`tidepool/codegen/CLAUDE.md` "HaskellValue handles and scope closure"). This
    /// is the settled-payload shape the self-harness's outer effect requests
    /// hit: `withHandler`/green-thread/`after` payloads carry a closure, and
    /// parking must observe successfully rather than erroring
    /// "cannot observe Function without forcing or applying it".
    #[test]
    fn observe_handle_bridges_a_bare_function_as_the_closure_sentinel() {
        let (mut machine, program_a) = PreparedMachine::new(
            s3_closure_producer_program(),
            PreparedMachineOptions {
                nursery_bytes: RunOptions::default().nursery_bytes,
            },
        )
        .expect("A installs");
        let call = PreparedCallOptions {
            observation_budget: RunOptions::default().observation_budget,
            collect_before_observation: false,
        };
        let produced = machine
            .run_entry_retained(program_a, ValueId(0), &[], call, RealmId::ROOT)
            .expect("A produces its retained closure f");
        let [PreparedResult::Managed(handle_f)] = produced.values.as_slice() else {
            panic!("A must return one managed closure");
        };
        // Confirm the object really is a bare, un-wrapped callable: peeling
        // it as a constructor layer still gets the typed refusal (unchanged
        // behavior for `inspect_outer`/`inspect_constructor`).
        assert!(matches!(
            machine.inspect_outer(*handle_f, RealmId::ROOT),
            Err(ExecutionError::Observation(
                super::super::ObservationFailure::Unobservable(
                    tidepool_heap::execution_descriptor::ObjectKind::Function
                )
            ))
        ));
        let observed = machine
            .observe_handle(
                program_a,
                *handle_f,
                RunOptions::default().observation_budget,
            )
            .expect("a bare function observes to the closure sentinel, not an error");
        assert!(matches!(
            observed,
            HaskellValue::Con(id, ref fields)
                if id == crate::observation::CLOSURE_SENTINEL && fields.is_empty()
        ));
        assert!(machine.release(*handle_f));
        assert_eq!(machine.handle_count(), 0);
        assert_eq!(machine.disposition(), MachineDisposition::Reusable);
    }

    // ---- S3 test (3): rep mismatch, evaluatedness mismatch, unknown handle:
    // typed errors, machine Reusable, no slot claimed. ---------------------

    #[test]
    fn s3_test3_rep_mismatch_is_a_typed_import_shape_error_no_slot_claimed() {
        let (mut machine, program_a) = PreparedMachine::new(
            s3_field_producer_program(),
            PreparedMachineOptions {
                nursery_bytes: RunOptions::default().nursery_bytes,
            },
        )
        .expect("A installs");
        let call = PreparedCallOptions {
            observation_budget: RunOptions::default().observation_budget,
            collect_before_observation: false,
        };
        let produced = machine
            .run_entry_retained(program_a, ValueId(0), &[], call, RealmId::ROOT)
            .expect("A produces its retained Field(99)");
        let [PreparedResult::Managed(handle_a)] = produced.values.as_slice() else {
            panic!("A must return one managed constructor");
        };
        let mut imports = ImportBindings::new();
        imports.insert(s3_field_producer_identity(), *handle_a);
        let error = install_linked(
            &mut machine,
            &s3_import_consumer_program(
                s3_field_producer_identity(),
                RuntimeRep::UnliftedRef,
                false,
            ),
            imports,
        )
        .expect_err("a declared UnliftedRef import must not accept a LiftedRef handle");
        assert!(
            matches!(
                error,
                ExecutionError::ImportShape {
                    expected: ImportShapeFact::Representation(RuntimeRep::UnliftedRef),
                    found: ImportShapeFact::Representation(RuntimeRep::LiftedRef),
                    ..
                }
            ),
            "expected a typed rep-mismatch ImportShape error, got {error:?}"
        );
        assert_eq!(machine.disposition(), MachineDisposition::Reusable);

        let result = machine
            .run_entry(program_a, ValueId(0), &[], call, RealmId::ROOT)
            .expect("A still runs correctly after the rejected install");
        assert!(matches!(
            result.values.as_slice(),
            [tidepool_bridge::HaskellValue::Con(id, fields)]
                if *id == tidepool_repr::DataConId(960)
                    && matches!(
                        fields.as_slice(),
                        [tidepool_bridge::HaskellValue::Lit(tidepool_repr::Literal::LitInt(99))]
                    )
        ));
        assert!(machine.release(*handle_a));
    }

    #[test]
    fn s3_test3_evaluatedness_mismatch_is_a_typed_import_shape_error_no_slot_claimed() {
        let (mut machine, program_a) = PreparedMachine::new(
            outer_with_function_field_program(),
            PreparedMachineOptions {
                nursery_bytes: RunOptions::default().nursery_bytes,
            },
        )
        .expect("A installs");
        let call = PreparedCallOptions {
            observation_budget: RunOptions::default().observation_budget,
            collect_before_observation: false,
        };
        let produced = machine
            .run_entry_retained(program_a, ValueId(0), &[], call, RealmId::ROOT)
            .expect("A produces its Envelope(f, unforced)");
        let [PreparedResult::Managed(outer)] = produced.values.as_slice() else {
            panic!("A's producer must return one managed Envelope");
        };
        let PreparedOuter::Constructor { fields, .. } = machine
            .inspect_outer(*outer, RealmId::ROOT)
            .expect("A's outer inspects without forcing its unforced field");
        let [PreparedResult::Managed(f), PreparedResult::Managed(unforced)] = fields.as_slice()
        else {
            panic!("Envelope's fields must both remain retained, opaque managed handles");
        };
        let identity = testing::identity("S3ImportMismatch", "unforced");
        let mut imports = ImportBindings::new();
        imports.insert(identity.clone(), *unforced);
        let error = install_linked(
            &mut machine,
            &s3_import_consumer_program(identity, RuntimeRep::LiftedRef, true),
            imports,
        )
        .expect_err("an unforced, never-entered thunk must not satisfy required_evaluated");
        assert!(
            matches!(
                error,
                ExecutionError::ImportShape {
                    expected: ImportShapeFact::Evaluated(true),
                    found: ImportShapeFact::Evaluated(false),
                    ..
                }
            ),
            "expected a typed evaluatedness-mismatch ImportShape error, got {error:?}"
        );
        assert_eq!(machine.disposition(), MachineDisposition::Reusable);

        assert!(machine.release(*outer));
        assert!(machine.release(*f));
        assert!(machine.release(*unforced));
    }

    #[test]
    fn s3_test3_unknown_handle_is_typed_no_slot_claimed() {
        let (mut machine, _program_a) = PreparedMachine::new(
            s3_field_producer_program(),
            PreparedMachineOptions {
                nursery_bytes: RunOptions::default().nursery_bytes,
            },
        )
        .expect("A installs");
        let error = install_linked(
            &mut machine,
            &s3_import_consumer_program(s3_field_producer_identity(), RuntimeRep::LiftedRef, false),
            ImportBindings::new(),
        )
        .expect_err("a declared import with no supplied handle must be refused");
        assert!(
            matches!(error, ExecutionError::UnknownPreparedHandle),
            "expected the typed UnknownPreparedHandle error, got {error:?}"
        );
        assert_eq!(machine.disposition(), MachineDisposition::Reusable);
    }

    // ---- S3b: import-holding heap tops; the default-only Case shortcut ---

    /// B for S3b test (1): a top-level `HeapRhs::Constructor` binding
    /// `Pair(import, 7)` -- `image.rs::heap_top_partition` classifies this
    /// as a heap top purely because its first field is
    /// `Atom::Ref(ValueRef::Global(..))`, so it is materialized fresh at
    /// install time (never through generated code) and its import field must
    /// already resolve when `initialize_heap_tops` runs. The entry (this
    /// same top) simply returns it.
    fn s3b_pair_import_holder_program(
        identity: SymbolIdentity,
    ) -> tidepool_repr::execution_schema::LinkedProgram {
        let mut wire = testing::wire_program();
        wire.globals = vec![GlobalDecl {
            identity: identity.clone(),
            rep: RuntimeRep::LiftedRef,
            entry_signature: None,
            required_evaluated: true,
            required_generation: None,
        }];
        wire.constructors.push(ConstructorDecl {
            identity: tidepool_repr::execution_schema::testing::constructor_identity(
                testing::identity("S3bImportTop", "Pair"),
                testing::identity("S3bImportTop", "Pair"),
            ),
            host_id: tidepool_repr::DataConId(965),
            result_rep: RuntimeRep::LiftedRef,
            tag: 1,
            family_size: 1,
            field_reps: vec![RuntimeRep::LiftedRef, RuntimeRep::Int(64)],
            strict_fields: vec![true, true],
            layout: CheckedLayout {
                fields: vec![
                    FieldLayout {
                        rep: RuntimeRep::LiftedRef,
                        offset: 0,
                    },
                    FieldLayout {
                        rep: RuntimeRep::Int(64),
                        offset: 8,
                    },
                ],
                alignment: 8,
                payload_size: 16,
                root_mask: vec![true, false],
            },
        });
        let Group::NonRecursive(top) = &mut wire.bindings[0] else {
            unreachable!()
        };
        top.binding.rhs = HeapRhs::Constructor {
            constructor: ConstructorId(0),
            fields: vec![
                Atom::Ref(ValueRef::Global(GlobalId(0))),
                Atom::Scalar(ScalarLiteral::Int {
                    bits: 64,
                    bytes: 7_i64.to_be_bytes().to_vec(),
                }),
            ],
        };
        // A bare Constructor top has no body index into the expression
        // arena (`wire_program()`'s default node was the now-replaced
        // Function rhs's body); leaving it in place fails validation with
        // an unreachable-node error (see
        // `execution_schema::validation::top_metadata_errors_precede_earlier_rhs_errors`
        // for the same pattern).
        wire.expressions.nodes.clear();
        let prepared = testing::prepare(wire).expect("s3b pair import holder fixture");
        let mut imports = MachineImports::default();
        imports.values.insert(
            identity.clone(),
            ImportedValue {
                identity,
                rep: RuntimeRep::LiftedRef,
                entry_signature: None,
                evaluated: true,
                generation: 0,
            },
        );
        link_program(prepared, &imports).expect("s3b pair import holder fixture links")
    }

    /// S3b test (1): a top-level constructor binding -- not a `Thunk` or
    /// `Function`, a bare heap top materialized only at install time -- whose
    /// own field IS the cross-program import. Proves `install`'s ordering
    /// contract: `publish_imports` runs before `initialize_heap_tops` reads
    /// the import slot to resolve this field (`run.rs::write_atoms`'s
    /// `Global` arm), on both the first-program and later-program install
    /// branches. Correct field resolution survives forced collections on
    /// both sides.
    #[test]
    fn s3b_import_holding_top_is_a_heap_top_published_after_import_slots() {
        let (mut machine, program_a) = PreparedMachine::new(
            s3_field_producer_program(),
            PreparedMachineOptions {
                nursery_bytes: RunOptions::default().nursery_bytes,
            },
        )
        .expect("A installs");
        let call = PreparedCallOptions {
            observation_budget: RunOptions::default().observation_budget,
            collect_before_observation: false,
        };
        let produced = machine
            .run_entry_retained(program_a, ValueId(0), &[], call, RealmId::ROOT)
            .expect("A produces its retained Field(99)");
        let [PreparedResult::Managed(handle_a)] = produced.values.as_slice() else {
            panic!("A must return one managed constructor");
        };
        let mut imports = ImportBindings::new();
        imports.insert(s3_field_producer_identity(), *handle_a);
        let program_b = install_linked(
            &mut machine,
            &s3b_pair_import_holder_program(s3_field_producer_identity()),
            imports,
        )
        .expect(
            "B installs: its import-holding top-level Pair is a heap top resolved at \
             install time, after the import slot is already published",
        );

        let pair = machine
            .run_entry_retained(program_b, ValueId(0), &[], call, RealmId::ROOT)
            .expect("B's entry returns its pre-materialized Pair top");
        let [PreparedResult::Managed(handle_pair)] = pair.values.as_slice() else {
            panic!("B must return one managed constructor");
        };
        let PreparedOuter::Constructor {
            identity: pair_identity,
            fields: pair_fields,
        } = machine
            .inspect_outer(*handle_pair, RealmId::ROOT)
            .expect("B's Pair inspects through the machine-wide descriptor union");
        assert_eq!(pair_identity, tidepool_repr::DataConId(965));
        let [PreparedResult::Managed(handle_field), PreparedResult::Scalar(local_field)] =
            pair_fields.as_slice()
        else {
            panic!("Pair must have one managed field and one scalar field");
        };
        assert_eq!(*local_field, 7);
        assert_eq!(
            machine.handle_current_pointer(*handle_a),
            machine.handle_current_pointer(*handle_field),
            "identity: Pair's own field resolves to A's own object, not a copy"
        );

        // Force real collections on both sides and re-read: the Pair top's
        // import field must still resolve to A's (possibly relocated)
        // object.
        let collect = PreparedCallOptions {
            collect_before_observation: true,
            ..call
        };
        let after_a = machine
            .run_entry_retained(program_a, ValueId(0), &[], collect, RealmId::ROOT)
            .expect("A's own entry still runs and forces a collection");
        let [PreparedResult::Managed(handle_a_after)] = after_a.values.as_slice() else {
            panic!("A must still return one managed constructor");
        };
        let pair_after = machine
            .run_entry_retained(program_b, ValueId(0), &[], collect, RealmId::ROOT)
            .expect("B's entry still returns its Pair top and forces a collection");
        let [PreparedResult::Managed(handle_pair_after)] = pair_after.values.as_slice() else {
            panic!("B must still return one managed constructor");
        };
        let PreparedOuter::Constructor {
            fields: pair_fields_after,
            ..
        } = machine
            .inspect_outer(*handle_pair_after, RealmId::ROOT)
            .expect("B's re-read Pair still inspects correctly after collection");
        let [PreparedResult::Managed(handle_field_after), PreparedResult::Scalar(local_field_after)] =
            pair_fields_after.as_slice()
        else {
            panic!("Pair must still have one managed field and one scalar field");
        };
        assert_eq!(*local_field_after, 7);
        assert_eq!(
            machine.handle_current_pointer(*handle_a_after),
            machine.handle_current_pointer(*handle_field_after),
            "Pair's field still resolves to A's own (possibly relocated) object after \
             collections on both sides"
        );

        assert!(machine.release(*handle_a));
        assert!(machine.release(*handle_field));
        assert!(machine.release(*handle_pair));
        assert!(machine.release(*handle_a_after));
        assert!(machine.release(*handle_field_after));
        assert!(machine.release(*handle_pair_after));
        assert_eq!(machine.handle_count(), 0);
        assert_eq!(machine.disposition(), MachineDisposition::Reusable);
    }

    /// B for S3b test (2): compiled STANDALONE (`CompiledProgram::compile`,
    /// never `compile_for_install`) -- it shares no constructor descriptor
    /// with A at all, only the import. Its entry does a default-only
    /// algebraic `Case` on the imported, required-evaluated constructor and
    /// returns a LOCAL scalar from the default branch.
    fn s3b_default_only_case_consumer_program(
        identity: SymbolIdentity,
    ) -> tidepool_repr::execution_schema::LinkedProgram {
        let mut wire = testing::wire_program();
        wire.signatures[0] = Signature {
            arguments: vec![],
            results: ResultContract::Returns(vec![RuntimeRep::Int(64)]),
        };
        wire.globals = vec![GlobalDecl {
            identity: identity.clone(),
            rep: RuntimeRep::LiftedRef,
            entry_signature: None,
            required_evaluated: true,
            required_generation: None,
        }];
        wire.expressions.nodes = vec![
            ExprFrame::Return(vec![Atom::Ref(ValueRef::Global(GlobalId(0)))]),
            ExprFrame::Return(vec![Atom::Scalar(ScalarLiteral::Int {
                bits: 64,
                bytes: 123_i64.to_be_bytes().to_vec(),
            })]),
            ExprFrame::Case {
                scrutinee: 0,
                binder: ValueId(49),
                scrutinee_results: ResultContract::Returns(vec![RuntimeRep::LiftedRef]),
                kind: CaseKind::Algebraic(tidepool_repr::execution_schema::testing::type_identity(
                    testing::identity("S3ImportStandalone", "Field"),
                )),
                alternatives: vec![Alternative {
                    pattern: AlternativePattern::Default,
                    binders: vec![],
                    body: 1,
                }],
            },
        ];
        let Group::NonRecursive(top) = &mut wire.bindings[0] else {
            unreachable!()
        };
        top.binding.rhs = HeapRhs::Function {
            signature: SignatureId(0),
            parameters: vec![],
            captures: vec![],
            body: 2,
        };
        let prepared = testing::prepare(wire).expect("s3b default-only case consumer fixture");
        let mut imports = MachineImports::default();
        imports.values.insert(
            identity.clone(),
            ImportedValue {
                identity,
                rep: RuntimeRep::LiftedRef,
                entry_signature: None,
                evaluated: true,
                generation: 0,
            },
        );
        link_program(prepared, &imports).expect("s3b default-only case consumer fixture links")
    }

    /// S3b test (2): `emit_algebraic_dispatch`'s default-only shortcut (no
    /// named alternatives means there is nothing for a header comparison to
    /// rule out) lets a genuinely generated `Case` dispatch on a foreign
    /// import even when the compiling program shares NO interned descriptor
    /// with the producer -- B here is compiled standalone, unlike
    /// [`x1_generated_case_reads_a_foreign_constructor_through_the_interned_descriptor`],
    /// which needs `compile_for_install` because it names a real
    /// alternative.
    #[test]
    fn s3b_default_only_case_on_an_import_skips_dispatch() {
        let (mut machine, program_a) = PreparedMachine::new(
            s3_field_producer_program(),
            PreparedMachineOptions {
                nursery_bytes: RunOptions::default().nursery_bytes,
            },
        )
        .expect("A installs");
        let call = PreparedCallOptions {
            observation_budget: RunOptions::default().observation_budget,
            collect_before_observation: false,
        };
        let produced = machine
            .run_entry_retained(program_a, ValueId(0), &[], call, RealmId::ROOT)
            .expect("A produces its retained Field(99)");
        let [PreparedResult::Managed(handle_a)] = produced.values.as_slice() else {
            panic!("A must return one managed constructor");
        };
        let mut imports = ImportBindings::new();
        imports.insert(s3_field_producer_identity(), *handle_a);
        let program_b = install_linked(
            &mut machine,
            &s3b_default_only_case_consumer_program(s3_field_producer_identity()),
            imports,
        )
        .expect(
            "B installs standalone -- it shares no constructor descriptor with A, only \
             the default-only case shortcut lets its generated Case dispatch on the import",
        );

        let result = machine
            .run_entry(program_b, ValueId(0), &[], call, RealmId::ROOT)
            .expect(
                "B's default-only algebraic Case never compares the scrutinee's header \
                 against B's own (empty) descriptor family, so it reaches the default branch \
                 without a foreign-constructor trap",
            );
        assert!(matches!(
            result.values.as_slice(),
            [tidepool_bridge::HaskellValue::Lit(
                tidepool_repr::Literal::LitInt(123)
            )]
        ));
        assert_eq!(machine.disposition(), MachineDisposition::Reusable);
        assert!(machine.release(*handle_a));
        assert_eq!(machine.handle_count(), 0);
    }

    // ---- S2b: GC residuals -------------------------------------------
    //
    // T1's managed-argument crossing (`t1_managed_argument_crosses_...`)
    // forces collections while B is live, but the value that must survive
    // (the argument) is threaded through `argument_area`'s explicit
    // `register_rust_root` calls -- a root source independent of native
    // frame walking entirely. So it proves the collector correctly moves
    // and updates a *registered root*, but not that the stack-map CHAIN
    // (`MachineState::stack_map_registries`, `gc/frame_walker.rs`) is
    // consulted correctly for a SECOND installed program's own live
    // native frames: a mutation truncating the chain to only the
    // first-installed program's registry passes every existing test
    // (confirmed empirically). `s2b_second_program_native_frame` below closes that gap: a
    // cons-list built entirely by nested `Let`s within ONE native call,
    // where each cell is a bare Cranelift-tracked local (never wrapped in
    // an explicit root) that must stay live and correctly relocatable
    // across the NEXT cell's allocation -- exactly the case a
    // stack-map-chain bug corrupts.

    /// A `List` family: `Nil` (tag 1, no fields) and `Cons { tail: LiftedRef }`
    /// (tag 2, one field). `field_reps`/`layout` deliberately carry only the
    /// recursive link -- no `head` -- so the fixture stays minimal while
    /// still giving every non-base cell one managed field a collector must
    /// trace and relocate.
    fn push_list_constructors(
        wire: &mut tidepool_repr::execution_schema::WireProgram,
        family: &str,
    ) {
        wire.constructors.push(ConstructorDecl {
            identity: tidepool_repr::execution_schema::testing::constructor_identity(
                testing::identity(family, "Nil"),
                testing::identity(family, "List"),
            ),
            host_id: tidepool_repr::DataConId(0), // overwritten per call site below
            result_rep: RuntimeRep::LiftedRef,
            tag: 1,
            family_size: 2,
            field_reps: vec![],
            strict_fields: vec![],
            layout: CheckedLayout {
                fields: vec![],
                alignment: 1,
                payload_size: 0,
                root_mask: vec![],
            },
        });
        wire.constructors.push(ConstructorDecl {
            identity: tidepool_repr::execution_schema::testing::constructor_identity(
                testing::identity(family, "Cons"),
                testing::identity(family, "List"),
            ),
            host_id: tidepool_repr::DataConId(0), // overwritten per call site below
            result_rep: RuntimeRep::LiftedRef,
            tag: 2,
            family_size: 2,
            field_reps: vec![RuntimeRep::LiftedRef],
            strict_fields: vec![false],
            layout: CheckedLayout {
                fields: vec![FieldLayout {
                    rep: RuntimeRep::LiftedRef,
                    offset: 0,
                }],
                alignment: 8,
                payload_size: 8,
                root_mask: vec![true],
            },
        });
    }

    /// B's own entry: build a `length`-long `Cons` chain entirely within
    /// one native call via nested `Let`s (no Rust-registered root touches
    /// any cell but the function's own final return value), then return
    /// it. Each `Cons(tail)` cell's `tail` field is a bare Cranelift local
    /// live across the NEXT cell's own allocation -- the property a
    /// truncated stack-map chain corrupts. `family` distinguishes this
    /// program's constructor identities from a second installed program's
    /// (two programs may not declare one identity differently).
    fn stack_map_chain_list_program(
        family: &str,
        nil_host_id: u64,
        cons_host_id: u64,
        length: u32,
    ) -> tidepool_repr::execution_schema::LinkedProgram {
        let mut wire = testing::wire_program();
        wire.signatures[0] = Signature {
            arguments: vec![],
            results: ResultContract::Returns(vec![RuntimeRep::LiftedRef]),
        };
        push_list_constructors(&mut wire, family);
        wire.constructors[0].host_id = tidepool_repr::DataConId(nil_host_id);
        wire.constructors[1].host_id = tidepool_repr::DataConId(cons_host_id);

        let base_local = ValueId(200);
        wire.expressions.nodes[0] = ExprFrame::Return(vec![Atom::Ref(ValueRef::Local(base_local))]);
        let mut body = 0;
        // Loop-iteration i is allocated LAST-to-FIRST as i goes 0..length
        // (each new Let wraps the previous as its own body, and a Let
        // allocates its own binding before entering its body -- see the
        // module's other Let-chain fixtures). So i == length - 1 (the
        // LAST pushed, OUTERMOST Let) is allocated FIRST and is the base
        // case (Nil); every other i is Cons(Local(id for i + 1)), the
        // cell allocated immediately before it.
        for i in 0..length {
            let id = ValueId(200 + i);
            let (constructor, fields) = if i == length - 1 {
                (ConstructorId(0), vec![])
            } else {
                let next_id = ValueId(200 + i + 1);
                (ConstructorId(1), vec![Atom::Ref(ValueRef::Local(next_id))])
            };
            wire.expressions.nodes.push(ExprFrame::Let {
                bindings: Group::NonRecursive(HeapBinding {
                    id,
                    rhs: HeapRhs::Constructor {
                        constructor,
                        fields,
                    },
                }),
                body,
            });
            body = wire.expressions.nodes.len() - 1;
        }

        let Group::NonRecursive(top) = &mut wire.bindings[0] else {
            unreachable!()
        };
        top.binding.rhs = HeapRhs::Function {
            signature: SignatureId(0),
            parameters: vec![],
            captures: vec![],
            body,
        };
        let prepared = testing::prepare(wire).expect("stack_map_chain_list_program fixture");
        link_program(prepared, &MachineImports::default())
            .expect("stack_map_chain_list_program fixture links")
    }

    /// The length-`n` `Cons` chain `program` returns, read back through
    /// `inspect_outer` (non-forcing, host-boundary observation -- a
    /// separate correctness signal from the collector's own internal
    /// tracing, confirming the chain a GC-surviving collector produced is
    /// actually the right shape and length, not merely non-crashing).
    fn read_list_length(
        machine: &mut PreparedMachine<'static>,
        cons_host_id: tidepool_repr::DataConId,
        nil_host_id: tidepool_repr::DataConId,
        mut handle: PreparedHandle,
    ) -> u32 {
        let mut length = 0;
        loop {
            let PreparedOuter::Constructor { identity, fields } = machine
                .inspect_outer(handle, RealmId::ROOT)
                .expect("list cell inspects");
            assert!(machine.release(handle));
            if identity == nil_host_id {
                assert!(fields.is_empty());
                return length;
            }
            assert_eq!(identity, cons_host_id);
            let [PreparedResult::Managed(tail)] = fields.as_slice() else {
                panic!("Cons must have exactly one managed field");
            };
            length += 1;
            handle = *tail;
        }
    }

    /// Test-only: force from-space poisoning for the duration of one S2b
    /// mutation-check test, following `gc_fault_recovery.rs`'s
    /// `DiagnosticOverrides` pattern. Poisoning fills a retired from-space
    /// buffer with an unmistakable tag after every collection, so a missed
    /// stack root (e.g. from a truncated stack-map chain) reads back as a
    /// deterministic failure instead of sometimes-correct garbage.
    struct PoisonGuard;

    impl PoisonGuard {
        fn enabled() -> Self {
            crate::host_fns::set_gc_poison(true);
            Self
        }
    }

    impl Drop for PoisonGuard {
        fn drop(&mut self) {
            crate::host_fns::clear_gc_poison_override();
        }
    }

    /// S2b test 1: a collection triggered from WITHIN a second installed
    /// program's own live native call, tracing a value that is a bare
    /// Cranelift local (not a registered Rust root). A's own tiny CAF
    /// installs first (so its stack-map registry occupies the chain's
    /// first slot); B, installed second under a small nursery, builds a
    /// 40-cell chain that cannot fit without at least one mid-call
    /// collection, and each cell but the last is live only as a Cranelift
    /// local across the next cell's own allocation.
    #[test]
    fn s2b_second_program_native_frame_is_walked_through_the_stack_map_chain() {
        let _poison_guard = PoisonGuard::enabled();
        // 40 Cons cells are 640 bytes of payload+header: under a 256-byte
        // nursery the chain CANNOT be built without collecting while B's
        // own frame, holding the previous cell as a bare local, is live.
        // (Under the 4096-byte default it fit entirely, and the one
        // collection the test used to observe was result retention after B
        // had returned -- a window in which a truncated chain is harmless.)
        let (mut machine, program_a) = PreparedMachine::new(
            first(&base_program(995)),
            PreparedMachineOptions { nursery_bytes: 256 },
        )
        .expect("A installs first, occupying the chain's first stack-map slot");
        let program_b = install_linked(
            &mut machine,
            &stack_map_chain_list_program("S2bChain", 920, 921, 40),
            ImportBindings::new(),
        )
        .expect("B installs second, extending the shared stack-map chain");

        let call_bridged = PreparedCallOptions {
            observation_budget: RunOptions::default().observation_budget,
            collect_before_observation: false,
        };
        let call_retained = PreparedCallOptions {
            observation_budget: 0,
            collect_before_observation: false,
        };
        let a_result = machine
            .run_entry(program_a, ValueId(0), &[], call_bridged, RealmId::ROOT)
            .expect("A's own entry still runs correctly alongside B");
        assert!(matches!(
            a_result.values.as_slice(),
            [tidepool_bridge::HaskellValue::Con(id, fields)]
                if *id == tidepool_repr::DataConId(995) && fields.is_empty()
        ));

        let b_result = machine
            .run_entry_retained(program_b, ValueId(0), &[], call_retained, RealmId::ROOT)
            .expect(
                "B builds its 40-cell chain across at least one mid-call collection; if the \
                 stack-map chain only resolved A's registry, B's own live locals at that \
                 collection would be missed and the run would corrupt or crash rather than \
                 return cleanly",
            );
        assert!(
            b_result.collections >= 2,
            "640 bytes of Cons cells in a 256-byte nursery must force at least two \
             collections DURING B's own native call, before the one result retention \
             adds (collect_before_observation is false here). Mutation-checked: with \
             `MachineState::stack_map_registries` truncated to A's registry this call \
             fails with IncompletePromotion(InvalidManagedPointer), the dangling tail \
             a missed root left pointing into the poisoned retired semispace"
        );
        let [PreparedResult::Managed(list)] = b_result.values.as_slice() else {
            panic!("B must return one managed list head");
        };
        let length = read_list_length(
            &mut machine,
            tidepool_repr::DataConId(921),
            tidepool_repr::DataConId(920),
            *list,
        );
        assert_eq!(
            length, 39,
            "the full 39-Cons/1-Nil chain must read back intact after collection(s) \
             during its own construction"
        );
        assert_eq!(machine.handle_count(), 0);
        assert_eq!(machine.disposition(), MachineDisposition::Reusable);
    }

    /// S2b test 2: retention of one of A's genuinely STATIC (not nursery)
    /// objects through B, exercising the machine-wide static-region SET
    /// (`observe.rs`'s `self.statics` union, `machine.rs`'s
    /// `prepared_static_reference` promotion check) rather than a single
    /// program's own region. `field_constructor_program`'s CAF is
    /// memoized: A's own repeated entry calls make its result an
    /// old-space-stable value the SECOND time it is read, which
    /// `promote_prepared`'s already-stable fast path (`admit`/
    /// `prepared_static_reference`) must recognize through the union, not
    /// only A's own region, when B is the one holding the handle.
    #[test]
    fn s2b_a_static_object_is_retained_through_b_via_the_shared_static_region_set() {
        let _poison_guard = PoisonGuard::enabled();
        let (mut machine, program_a) = PreparedMachine::new(
            field_constructor_program(985),
            PreparedMachineOptions {
                nursery_bytes: RunOptions::default().nursery_bytes,
            },
        )
        .expect("A installs first, occupying the chain's first static-region slot");
        let program_b = install_linked(
            &mut machine,
            &managed_argument_consumer_program(),
            ImportBindings::new(),
        )
        .expect("B installs second, extending the shared static-region set");

        let call = PreparedCallOptions {
            observation_budget: 0,
            collect_before_observation: false,
        };
        let produced = machine
            .run_entry_retained(program_a, ValueId(0), &[], call, RealmId::ROOT)
            .expect("A produces its retained constructor");
        let [PreparedResult::Managed(handle)] = produced.values.as_slice() else {
            panic!("A must return one managed constructor");
        };

        // B accepts A's already-retained (old-space-stable) handle as a
        // managed argument; its own 32 throwaway allocations force a
        // collection whose promotion path must recognize the argument as
        // already stable through the machine-wide static/old-space union,
        // not corrupt or duplicate it.
        let consumed = machine
            .run_entry_retained(
                program_b,
                ValueId(0),
                &[PreparedInput::Managed(*handle)],
                call,
                RealmId::ROOT,
            )
            .expect("B accepts A's already-stable handle and collects during its own call");
        let [PreparedResult::Managed(returned)] = consumed.values.as_slice() else {
            panic!("B must retain the returned argument");
        };
        let PreparedOuter::Constructor { identity, .. } = machine
            .inspect_outer(*returned, RealmId::ROOT)
            .expect("the returned handle inspects through the machine-wide union");
        assert_eq!(identity, tidepool_repr::DataConId(985));
        assert_eq!(
            machine.handle_current_pointer(*handle),
            machine.handle_current_pointer(*returned),
            "identity: B returned the SAME already-stable object A produced"
        );
        assert!(machine.release(*handle));
        assert!(machine.release(*returned));
        assert_eq!(machine.handle_count(), 0);
        assert_eq!(machine.disposition(), MachineDisposition::Reusable);
    }

    pub(super) fn declaring_site_image(site: u64) -> Arc<CompiledProgram> {
        use tidepool_repr::execution_schema::{SiteDelivery, SiteRow, TypeNodeId};
        let mut wire = testing::wire_program();
        wire.types = testing::closed_type_graph(
            testing::identity("DeclaringSite", "Reply"),
            tidepool_repr::type_graph::DeclarationForm::Text,
        );
        wire.sites.push(SiteRow {
            site,
            origin: "DeclaringSite.hs:1".into(),
            ordinal: 0,
            delivery: SiteDelivery::HostAnswer,
            wire: TypeNodeId(0),
            inputs: vec![TypeNodeId(0)],
        });
        Arc::new(
            CompiledProgram::compile(
                &link_program(testing::prepare(wire).unwrap(), &MachineImports::default()).unwrap(),
            )
            .unwrap(),
        )
    }

    pub(super) fn claim_declaring_site(
        machine: &mut PreparedMachine<'_>,
        issuer: ProgramId,
        runner: ProgramId,
        payload: PreparedHandle,
        static_with_site: bool,
    ) -> PreparedHandle {
        let realm = RealmId::fresh();
        let continuation = machine.retain_top(runner, ValueId(0)).unwrap();
        assert!(machine.rehome_handle(continuation.raw(), realm));
        let reply = if static_with_site {
            crate::resource_ledger::PreparedReplyEvidence::StaticWithSite {
                owner: runner,
                constructor: DataConId(0),
                node: tidepool_repr::execution_schema::TypeNodeId(0),
                site_owner: issuer,
                site_row: 0,
                payload_field: 0,
                capture_input: Some(0),
            }
        } else {
            crate::resource_ledger::PreparedReplyEvidence::AtSite {
                owner: issuer,
                row: 0,
            }
        };
        let frame = machine
            .park(
                continuation,
                realm,
                Some(payload),
                ParkRequest {
                    principal: PrincipalId::SYSTEM,
                    effect_policy: EffectRunPolicy::SuspendAll,
                    live_payload: LivePayloadPolicy::ValueField(0),
                    evidence: PreparedFrameEvidence {
                        reply,
                        runner,
                        resume_entry: ValueId(0),
                        continuation_rep: continuation.rep(),
                    },
                },
            )
            .unwrap();
        let raw = machine
            .take_live_payload_handle_owned_by(frame, Some(RealmId::ROOT))
            .unwrap()
            .unwrap();
        let value = machine.prepared_handle_of(raw).unwrap();
        let duplicate = machine.retain_handle_value(value, RealmId::ROOT).unwrap();
        assert!(machine.release(value));
        let (resumed, _) = machine.take_parked(frame).unwrap();
        assert!(machine
            .handles
            .handle(resumed.raw())
            .unwrap()
            .sites
            .to_set()
            .iter()
            .any(|site| site.owner() == issuer));
        assert!(machine.release(resumed));
        assert_eq!(machine.close_realm(realm), (0, 0));
        duplicate
    }

    #[test]
    fn declaring_site_custody_survives_claim_gc_transfer_and_reexport() {
        let options = PreparedMachineOptions { nursery_bytes: 128 };
        let callable = Arc::new(scalar_returning_function_program());
        let issuer_image = declaring_site_image(550_161_057_254);
        for static_with_site in [false, true] {
            let (mut sender, producer) =
                PreparedMachine::new_shared(callable.clone(), options).unwrap();
            let issuer = sender
                .install_shared(issuer_image.clone(), ImportBindings::new())
                .unwrap();
            let runner = sender
                .install_shared(
                    Arc::new(scalar_returning_function_program()),
                    ImportBindings::new(),
                )
                .unwrap();
            let unrelated_image = declaring_site_image(999);
            let unrelated = sender
                .install_shared(unrelated_image.clone(), ImportBindings::new())
                .unwrap();
            let payload = sender.retain_top(producer, ValueId(0)).unwrap();
            let retained =
                claim_declaring_site(&mut sender, issuer, runner, payload, static_with_site);
            let retired = sender.collect_major(sender.quiesce().unwrap()).unwrap();
            assert!(retired.programs.contains(&runner));
            assert!(retired.programs.contains(&unrelated));
            assert!(!retired.programs.contains(&issuer));
            assert_eq!(sender.handle_count(), 1);
            let parcel = sender.export_parcel(retained).unwrap();
            assert_eq!(parcel.images().len(), 2);
            assert!(parcel
                .images()
                .iter()
                .any(|image| Arc::ptr_eq(&image.image, &issuer_image)));
            assert!(!parcel
                .images()
                .iter()
                .any(|image| Arc::ptr_eq(&image.image, &unrelated_image)));
            assert!(sender.release(retained));
            assert_eq!(sender.handle_count(), 0);
            drop(sender);
            let (mut receiver, caller) = PreparedMachine::new_shared(
                Arc::new(CompiledProgram::compile(&scalar_dynamic_caller_program()).unwrap()),
                options,
            )
            .unwrap();
            for _ in 0..3 {
                receiver
                    .install_shared(
                        Arc::new(scalar_returning_function_program()),
                        ImportBindings::new(),
                    )
                    .unwrap();
            }
            let imported = receiver.import_parcel(parcel, RealmId::ROOT).unwrap();
            let dependency = *receiver
                .handles
                .handle(imported.value.raw())
                .unwrap()
                .sites
                .to_set()
                .iter()
                .next()
                .unwrap();
            assert_ne!(dependency.owner(), issuer);
            assert_eq!(
                receiver.programs.retained[&dependency.owner()]
                    .program
                    .get()
                    .definition_facts()
                    .sites[dependency.row()]
                .site,
                550_161_057_254
            );
            assert_eq!(
                receiver
                    .run_entry_retained(
                        caller,
                        ValueId(0),
                        &[PreparedInput::Managed(imported.value)],
                        PreparedCallOptions {
                            observation_budget: 100,
                            collect_before_observation: true
                        },
                        RealmId::ROOT
                    )
                    .unwrap()
                    .values,
                vec![PreparedResult::Scalar(7)]
            );
            receiver.collect_major(receiver.quiesce().unwrap()).unwrap();
            let repeated = receiver.export_parcel(imported.value).unwrap();
            assert_eq!(repeated.images().len(), 2);
            assert!(receiver.release(imported.value));
            drop(receiver);
            let (mut final_machine, _) =
                PreparedMachine::new_shared(Arc::new(scalar_returning_function_program()), options)
                    .unwrap();
            let third = final_machine
                .import_parcel(repeated, RealmId::fresh())
                .unwrap();
            let owner = final_machine.handle_realm(third.value).unwrap();
            assert_eq!(final_machine.close_realm(owner), (0, 1));
            let retired = final_machine
                .collect_major(final_machine.quiesce().unwrap())
                .unwrap();
            assert_eq!(final_machine.handle_count(), 0);
            assert!(retired.programs.iter().any(|program| {
                third
                    .programs
                    .iter()
                    .any(|(imported, _)| imported == program)
            }));
            assert_eq!(final_machine.residency().root_cells, 0);
        }
    }

    #[test]
    fn declaring_site_custody_follows_selected_construction_and_installed_imports() {
        let options = PreparedMachineOptions { nursery_bytes: 128 };
        let (mut machine, producer) =
            PreparedMachine::new_shared(Arc::new(scalar_returning_function_program()), options)
                .unwrap();
        let issuer = machine
            .install_shared(declaring_site_image(551), ImportBindings::new())
            .unwrap();
        let other_issuer = machine
            .install_shared(declaring_site_image(552), ImportBindings::new())
            .unwrap();
        let payload = machine.retain_top(producer, ValueId(0)).unwrap();
        let first = claim_declaring_site(&mut machine, issuer, producer, payload, true);
        let second_payload = machine.retain_top(producer, ValueId(0)).unwrap();
        let second =
            claim_declaring_site(&mut machine, other_issuer, producer, second_payload, false);
        let shape = machine
            .install_shared(
                Arc::new(boxed_shape_program(930, 931)),
                ImportBindings::new(),
            )
            .unwrap();
        let wrapper = machine
            .managed_builder(|mut builder| {
                let _unused =
                    builder.constructor(DataConId(931), [ManagedField::Handle(second)])?;
                let selected =
                    builder.constructor(DataConId(931), [ManagedField::Handle(first)])?;
                builder.finish(RealmId::ROOT, selected)
            })
            .unwrap();
        let PreparedOuter::Constructor { fields, .. } =
            machine.inspect_outer(wrapper, RealmId::ROOT).unwrap();
        let [PreparedResult::Managed(selected)] = fields.as_slice() else {
            panic!("managed field")
        };
        assert!(machine.release(first));
        assert!(machine.release(second));
        assert!(machine.release(wrapper));
        let identity = testing::identity("DeclaringSite", "saved");
        let linked = s3_closure_import_holder_program(identity.clone());
        let holder = install_linked(
            &mut machine,
            &linked,
            [(identity, *selected)].into_iter().collect(),
        )
        .unwrap();
        let entry = machine.retain_top(holder, ValueId(0)).unwrap();
        assert!(machine.release(*selected));
        let retired = machine.collect_major(machine.quiesce().unwrap()).unwrap();
        assert!(retired.programs.contains(&other_issuer));
        assert!(retired.programs.contains(&shape));
        assert!(!retired.programs.contains(&issuer));
        let result = machine
            .run_entry_retained(
                holder,
                ValueId(0),
                &[],
                PreparedCallOptions {
                    observation_budget: 100,
                    collect_before_observation: true,
                },
                RealmId::ROOT,
            )
            .unwrap();
        let [PreparedResult::Managed(result)] = result.values.as_slice() else {
            panic!("return import")
        };
        assert!(machine
            .handles
            .handle(result.raw())
            .unwrap()
            .sites
            .to_set()
            .iter()
            .all(|site| site.owner() == issuer));
        assert!(machine.release(*result));
        let parcel = machine.export_parcel(entry).unwrap();
        assert_eq!(parcel.images().len(), 3);
        drop(machine);
        let (mut receiver, _) =
            PreparedMachine::new_shared(Arc::new(scalar_returning_function_program()), options)
                .unwrap();
        let imported = receiver.import_parcel(parcel, RealmId::ROOT).unwrap();
        let second_parcel = receiver.export_parcel(imported.value).unwrap();
        assert_eq!(second_parcel.images().len(), 3);
        assert!(second_parcel.images().iter().any(|image| {
            image
                .image
                .definition_facts()
                .sites
                .iter()
                .any(|site| site.site == 551)
        }));
        assert!(!second_parcel.images().iter().any(|image| {
            image
                .image
                .definition_facts()
                .sites
                .iter()
                .any(|site| site.site == 552)
        }));
        assert!(receiver.release(imported.value));
        receiver.collect_major(receiver.quiesce().unwrap()).unwrap();
        assert_eq!(receiver.residency().root_cells, 0);
    }

    #[test]
    fn ordinary_numeric_site_lookalikes_have_no_declaring_image_custody() {
        let mut wire = testing::wire_program();
        wire.signatures[0].results = ResultContract::Returns(vec![RuntimeRep::LiftedRef]);
        wire.constructors.push(ConstructorDecl {
            identity: tidepool_repr::execution_schema::testing::constructor_identity(
                testing::identity("NumericSite", "Number"),
                testing::identity("NumericSite", "Number"),
            ),
            host_id: DataConId(40_501),
            result_rep: RuntimeRep::LiftedRef,
            tag: 1,
            family_size: 1,
            field_reps: vec![RuntimeRep::Int(64)],
            strict_fields: vec![true],
            layout: CheckedLayout {
                fields: vec![FieldLayout {
                    rep: RuntimeRep::Int(64),
                    offset: 0,
                }],
                alignment: 8,
                payload_size: 8,
                root_mask: vec![false],
            },
        });
        wire.expressions.nodes[0] = ExprFrame::Construct {
            constructor: ConstructorId(0),
            fields: vec![Atom::Scalar(ScalarLiteral::Int {
                bits: 64,
                bytes: 551_i64.to_be_bytes().to_vec(),
            })],
        };
        let code = Arc::new(
            CompiledProgram::compile(
                &link_program(testing::prepare(wire).unwrap(), &MachineImports::default()).unwrap(),
            )
            .unwrap(),
        );
        let options = PreparedMachineOptions { nursery_bytes: 128 };
        let (mut machine, producer) = PreparedMachine::new_shared(code, options).unwrap();
        let issuer = machine
            .install_shared(declaring_site_image(551), ImportBindings::new())
            .unwrap();
        let batch = machine
            .run_entry_retained(
                producer,
                ValueId(0),
                &[],
                PreparedCallOptions {
                    observation_budget: 100,
                    collect_before_observation: true,
                },
                RealmId::ROOT,
            )
            .unwrap();
        let [PreparedResult::Managed(value)] = batch.values.as_slice() else {
            panic!("boxed numeric value")
        };
        assert!(machine
            .handles
            .handle(value.raw())
            .unwrap()
            .sites
            .is_empty());
        let parcel = machine.export_parcel(*value).unwrap();
        assert!(
            parcel.images().is_empty(),
            "interned constructor and integer need no image"
        );
        let retired = machine.collect_major(machine.quiesce().unwrap()).unwrap();
        assert!(retired.programs.contains(&issuer));
        assert!(machine.release(*value));
        machine.collect_major(machine.quiesce().unwrap()).unwrap();
        assert_eq!(machine.residency().root_cells, 0);
    }

    #[test]
    fn malformed_declaring_site_manifest_refuses_before_native_import() {
        let options = PreparedMachineOptions { nursery_bytes: 128 };
        let callable = Arc::new(scalar_returning_function_program());
        let (mut sender, producer) =
            PreparedMachine::new_shared(callable.clone(), options).unwrap();
        let issuer_image = declaring_site_image(551);
        let issuer = sender
            .install_shared(issuer_image.clone(), ImportBindings::new())
            .unwrap();
        let payload = sender.retain_top(producer, ValueId(0)).unwrap();
        let value = claim_declaring_site(&mut sender, issuer, producer, payload, true);
        let mut parcel = sender.export_parcel(value).unwrap();
        parcel
            .images_mut()
            .iter_mut()
            .find(|image| Arc::ptr_eq(&image.image, &issuer_image))
            .unwrap()
            .image = callable.clone();
        let (mut receiver, _) = PreparedMachine::new_shared(callable, options).unwrap();
        let before = receiver.residency();
        assert!(matches!(
            receiver.import_parcel(parcel, RealmId::ROOT),
            Err(ExecutionError::Invariant(
                "import_parcel: declaring site row is absent"
            ))
        ));
        assert_eq!(receiver.residency().programs, before.programs);
        assert_eq!(receiver.residency().root_cells, before.root_cells);
        assert_eq!(receiver.handle_count(), 0);
        assert_eq!(receiver.disposition(), MachineDisposition::Reusable);
        assert!(sender.release(value));
        sender.collect_major(sender.quiesce().unwrap()).unwrap();
        assert_eq!(sender.residency().root_cells, 0);
    }

    #[test]
    fn declaring_site_transfer_histories_preserve_only_issued_dependencies() {
        use proptest::prelude::*;
        let options = PreparedMachineOptions { nursery_bytes: 128 };
        let callable = Arc::new(scalar_returning_function_program());
        let issuer_images = [declaring_site_image(551), declaring_site_image(552)];
        let mut config = proptest::test_runner::Config::with_source_file(file!());
        if std::env::var_os("PROPTEST_CASES").is_none() {
            config.cases = 32;
        }
        config.max_shrink_iters = 256;
        let mut config = proptest::test_runner::contextualize_config(config);
        config.test_name = Some(concat!(
            module_path!(),
            "::declaring_site_transfer_histories_preserve_only_issued_dependencies"
        ));
        let mut runner = proptest::test_runner::TestRunner::new(config);
        runner
            .run(&proptest::collection::vec(0_u8..5, 1..12), |operations| {
                let (mut machine, producer) =
                    PreparedMachine::new_shared(callable.clone(), options).unwrap();
                let issuer = machine
                    .install_shared(issuer_images[0].clone(), ImportBindings::new())
                    .unwrap();
                let payload = machine.retain_top(producer, ValueId(0)).unwrap();
                let mut value = claim_declaring_site(&mut machine, issuer, producer, payload, true);
                let mut expected = BTreeSet::from([551]);
                for operation in operations {
                    match operation {
                        0 => {
                            let duplicate =
                                machine.retain_handle_value(value, RealmId::ROOT).unwrap();
                            prop_assert!(machine.release(value));
                            value = duplicate;
                        }
                        1 => {
                            let previous = machine.handle_realm(value).unwrap();
                            let next = RealmId::fresh();
                            prop_assert!(machine.rehome_handle(value.raw(), next));
                            prop_assert_eq!(machine.close_realm(previous), (0, 0));
                        }
                        2 => {
                            machine.collect_major(machine.quiesce().unwrap()).unwrap();
                        }
                        3 => {
                            let parcel = machine.export_parcel(value).unwrap();
                            prop_assert_eq!(parcel.images().len(), expected.len() + 1);
                            prop_assert!(machine.release(value));
                            drop(machine);
                            let (mut receiver, _) =
                                PreparedMachine::new_shared(callable.clone(), options).unwrap();
                            receiver
                                .install_shared(
                                    Arc::new(scalar_returning_function_program()),
                                    ImportBindings::new(),
                                )
                                .unwrap();
                            let imported = receiver.import_parcel(parcel, RealmId::ROOT).unwrap();
                            value = imported.value;
                            machine = receiver;
                        }
                        4 if !expected.contains(&552) => {
                            // A payload carrying an older issued site crosses a new
                            // frame at a different site; both exact origins survive.
                            let current = machine
                                .install_shared(issuer_images[1].clone(), ImportBindings::new())
                                .unwrap();
                            value =
                                claim_declaring_site(&mut machine, current, current, value, false);
                            expected.insert(552);
                        }
                        _ => {}
                    }
                    let actual = machine
                        .handles
                        .handle(value.raw())
                        .unwrap()
                        .sites
                        .to_set()
                        .iter()
                        .map(|site| {
                            machine.programs.retained[&site.owner()]
                                .program
                                .get()
                                .definition_facts()
                                .sites[site.row()]
                            .site
                        })
                        .collect::<BTreeSet<_>>();
                    prop_assert_eq!(&actual, &expected);
                    prop_assert_eq!(machine.handle_count(), 1);
                }
                prop_assert!(machine.release(value));
                machine.collect_major(machine.quiesce().unwrap()).unwrap();
                prop_assert_eq!(machine.residency().root_cells, 0);
                Ok(())
            })
            .unwrap();
    }

    fn park_payload_for_test(
        machine: &mut PreparedMachine<'_>,
        program: ProgramId,
        realm: RealmId,
        payload: PreparedHandle,
    ) -> ContinuationId {
        let continuation = machine.retain_top(program, ValueId(2)).unwrap();
        assert!(machine.rehome_handle(continuation.raw(), realm));
        let id = machine
            .park(
                continuation,
                realm,
                Some(payload),
                ParkRequest {
                    principal: PrincipalId::SYSTEM,
                    effect_policy: EffectRunPolicy::SuspendAll,
                    live_payload: LivePayloadPolicy::ValueField(0),
                    evidence: PreparedFrameEvidence {
                        reply: crate::resource_ledger::PreparedReplyEvidence::AtSite {
                            owner: program,
                            row: 0,
                        },
                        runner: program,
                        resume_entry: ValueId(2),
                        continuation_rep: continuation.rep(),
                    },
                },
            )
            .unwrap();
        assert!(!machine.release(payload));
        id
    }

    #[test]
    fn parked_unlifted_payload_keeps_its_rep_and_runs_an_exact_consumer() {
        let (mut machine, program) = PreparedMachine::new_shared(
            Arc::new(unlifted_parcel_program()),
            PreparedMachineOptions { nursery_bytes: 64 },
        )
        .unwrap();
        let realm = RealmId::fresh();
        let owner = RealmId::fresh();
        let call = PreparedCallOptions {
            observation_budget: 100,
            collect_before_observation: true,
        };
        let result = machine
            .run_entry_retained(program, ValueId(0), &[], call, realm)
            .unwrap();
        let [PreparedResult::Managed(payload)] = result.values.as_slice() else {
            panic!("unlifted array")
        };
        assert_eq!(payload.rep(), RuntimeRep::UnliftedRef);
        let id = park_payload_for_test(&mut machine, program, realm, *payload);
        assert_eq!(machine.handle_count(), 0);
        assert_eq!(machine.total_persistent_roots(), 1);
        // Minor collection while the frame owns the payload, followed by a
        // major collection that must retain both code and the payload graph.
        machine
            .run_entry(program, ValueId(0), &[], call, RealmId::ROOT)
            .unwrap();
        let token = machine.quiesce().unwrap();
        machine.collect_major(token).unwrap();
        let raw = machine
            .take_live_payload_handle_owned_by(id, Some(owner))
            .unwrap()
            .unwrap();
        assert!(machine.take_live_payload_handle(id).unwrap().is_none());
        let claimed = machine.prepared_handle_of(raw).unwrap();
        assert_eq!(claimed.rep(), RuntimeRep::UnliftedRef);
        assert_eq!(machine.handle_realm(claimed), Some(owner));
        assert_eq!(machine.close_realm(realm), (1, 0));
        assert_eq!(machine.parked_count(), 0);
        assert_eq!(machine.stowed_roots_count(), 0);
        let consumed = machine
            .run_entry_retained(
                program,
                ValueId(1),
                &[PreparedInput::Managed(claimed)],
                call,
                owner,
            )
            .unwrap();
        assert_eq!(consumed.values, vec![PreparedResult::Scalar(7)]);
        assert_eq!(machine.close_realm(owner), (0, 1));
        assert_eq!(machine.total_persistent_roots(), 0);
        assert_eq!(machine.handle_count(), 0);
        assert_eq!(machine.residency().root_cells, 0);
    }

    #[test]
    fn payload_code_stays_live_before_and_after_atomic_parking() {
        let (mut machine, producer) = PreparedMachine::new_shared(
            Arc::new(scalar_returning_function_program()),
            PreparedMachineOptions { nursery_bytes: 64 },
        )
        .unwrap();
        let runner = install_linked(
            &mut machine,
            &scalar_dynamic_caller_program(),
            ImportBindings::new(),
        )
        .unwrap();
        let payload = machine.retain_top(producer, ValueId(0)).unwrap();
        let continuation = machine.retain_top(runner, ValueId(0)).unwrap();
        let realm = RealmId::fresh();
        assert!(machine.rehome_handle(continuation.raw(), realm));
        // The payload is the only owner of P; Q's continuation and evidence
        // cannot keep P alive accidentally. Delay parking across a real GC.
        let receipt = machine.collect_major(machine.quiesce().unwrap()).unwrap();
        assert!(receipt.programs.is_empty());
        let id = machine
            .park(
                continuation,
                realm,
                Some(payload),
                ParkRequest {
                    principal: PrincipalId::SYSTEM,
                    effect_policy: EffectRunPolicy::SuspendAll,
                    live_payload: LivePayloadPolicy::ValueField(0),
                    evidence: PreparedFrameEvidence {
                        reply: crate::resource_ledger::PreparedReplyEvidence::AtSite {
                            owner: runner,
                            row: 0,
                        },
                        runner,
                        resume_entry: ValueId(0),
                        continuation_rep: continuation.rep(),
                    },
                },
            )
            .unwrap();
        assert!(!machine.release(payload));
        let receipt = machine.collect_major(machine.quiesce().unwrap()).unwrap();
        assert!(receipt.programs.is_empty());
        let raw = machine.take_live_payload_handle(id).unwrap().unwrap();
        let claimed = machine.prepared_handle_of(raw).unwrap();
        let call = PreparedCallOptions {
            observation_budget: 100,
            collect_before_observation: true,
        };
        let result = machine
            .run_entry_retained(
                runner,
                ValueId(0),
                &[PreparedInput::Managed(claimed)],
                call,
                realm,
            )
            .unwrap();
        assert_eq!(result.values, vec![PreparedResult::Scalar(7)]);
        assert_eq!(machine.close_realm(realm), (1, 1));
        assert_eq!(machine.total_persistent_roots(), 0);
        let retired = machine.collect_major(machine.quiesce().unwrap()).unwrap();
        assert_eq!(retired.programs.len(), 2);
    }

    #[test]
    fn parked_payload_custody_settles_resume_close_and_foreign_refusal() {
        let code = Arc::new(unlifted_parcel_program());
        let options = PreparedMachineOptions { nursery_bytes: 64 };
        let (mut machine, program) =
            PreparedMachine::new_shared(Arc::clone(&code), options).unwrap();
        let (mut foreign, foreign_program) = PreparedMachine::new_shared(code, options).unwrap();
        let realm = RealmId::fresh();
        // A lifted function root follows the same receipt path, without
        // reconstructing its representation from a heap descriptor.
        let lifted = machine.retain_top(program, ValueId(2)).unwrap();
        let id = park_payload_for_test(&mut machine, program, realm, lifted);
        let raw = machine.take_live_payload_handle(id).unwrap().unwrap();
        let claimed = machine.prepared_handle_of(raw).unwrap();
        assert_eq!(claimed.rep(), RuntimeRep::LiftedRef);
        assert!(machine.release(claimed));
        let (continuation, _) = machine.take_parked(id).unwrap();
        assert!(machine.release(continuation));
        assert_eq!(machine.total_persistent_roots(), 0);

        let evidence = PreparedFrameEvidence {
            reply: crate::resource_ledger::PreparedReplyEvidence::AtSite {
                owner: program,
                row: 0,
            },
            runner: program,
            resume_entry: ValueId(2),
            continuation_rep: RuntimeRep::LiftedRef,
        };
        let request = || ParkRequest {
            principal: PrincipalId::SYSTEM,
            effect_policy: EffectRunPolicy::SuspendAll,
            live_payload: LivePayloadPolicy::None,
            evidence,
        };
        let same = machine.retain_top(program, ValueId(2)).unwrap();
        assert!(matches!(
            machine.park(same, RealmId::ROOT, Some(same), request()),
            Err(ExecutionError::UnknownPreparedHandle)
        ));
        assert_eq!(machine.total_persistent_roots(), 0);
        let continuation = machine.retain_top(program, ValueId(2)).unwrap();
        let mut wrong_rep = machine.retain_top(program, ValueId(2)).unwrap();
        wrong_rep.rep = RuntimeRep::UnliftedRef;
        assert!(matches!(
            machine.park(continuation, RealmId::ROOT, Some(wrong_rep), request()),
            Err(ExecutionError::UnknownPreparedHandle)
        ));
        assert_eq!(machine.total_persistent_roots(), 0);
        for close in [false, true] {
            let payload = machine.retain_top(program, ValueId(2)).unwrap();
            let id = park_payload_for_test(&mut machine, program, realm, payload);
            assert_eq!(machine.total_persistent_roots(), 1);
            if close {
                assert_eq!(machine.close_realm(realm), (1, 0));
            } else {
                let (continuation, _) = machine.take_parked(id).unwrap();
                assert_eq!(machine.total_persistent_roots(), 1);
                assert!(machine.release(continuation));
            }
            assert!(machine.take_live_payload_handle(id).unwrap().is_none());
            assert_eq!(machine.total_persistent_roots(), 0);
            assert_eq!(machine.stowed_roots_count(), 0);
        }
        let payload = machine.retain_top(program, ValueId(2)).unwrap();
        let continuation = foreign.retain_top(foreign_program, ValueId(2)).unwrap();
        let evidence = PreparedFrameEvidence {
            reply: crate::resource_ledger::PreparedReplyEvidence::AtSite {
                owner: foreign_program,
                row: 0,
            },
            runner: foreign_program,
            resume_entry: ValueId(2),
            continuation_rep: continuation.rep(),
        };
        assert!(matches!(
            foreign.park(
                continuation,
                RealmId::ROOT,
                Some(payload),
                ParkRequest {
                    principal: PrincipalId::SYSTEM,
                    effect_policy: EffectRunPolicy::SuspendAll,
                    live_payload: LivePayloadPolicy::None,
                    evidence,
                }
            ),
            Err(ExecutionError::UnknownPreparedHandle)
        ));
        assert_eq!(machine.total_persistent_roots(), 1);
        assert_eq!(machine.residency().root_cells, 1);
        assert_eq!(foreign.residency().root_cells, 0);
        assert!(machine.release(payload));
        assert_eq!(machine.residency().root_cells, 0);
        assert_eq!(machine.total_persistent_roots(), 0);
        assert_eq!(foreign.total_persistent_roots(), 0);
        assert_eq!(foreign.parked_count(), 0);
        assert_eq!(foreign.handle_count(), 0);
    }

    /// A parked frame owns its continuation's root for the whole park: the
    /// handle leaves the ledger and the persistent-root class, the value
    /// survives a forced collection while parked, `take_parked` hands it back
    /// as a resource-scope-owned handle that observes to the same value, a taken id
    /// is unknown afterwards, and closing the resource scope drops a parked frame and
    /// its stowed root. The rooting receipt holds at every step.
    #[test]
    fn a_parked_frame_roots_its_continuation_until_taken_or_its_realm_closes() {
        let (mut machine, program) = machine();
        let realm = RealmId::fresh();
        let call = PreparedCallOptions {
            observation_budget: 100,
            collect_before_observation: true,
        };
        let evidence = PreparedFrameEvidence {
            reply: crate::resource_ledger::PreparedReplyEvidence::AtSite {
                owner: program,
                row: 0,
            },
            runner: program,
            resume_entry: ValueId(0),
            continuation_rep: RuntimeRep::LiftedRef,
        };

        let batch = machine
            .run_entry_retained(program, ValueId(0), &[], call, realm)
            .expect("the CAF entry runs and retains its constructor");
        let [PreparedResult::Managed(continuation)] = batch.values.as_slice() else {
            panic!("the CAF entry returns one managed value");
        };
        let continuation = *continuation;
        let handles_before = machine.handle_count();
        let roots_before = machine.total_persistent_roots();

        // A handle from another resource scope is refused. Both inputs are consumed:
        // the continuation and any already-tenured live payload are released
        // because no parked frame took custody of them.
        let rejected_batch = machine
            .run_entry_retained(program, ValueId(0), &[], call, realm)
            .expect("a second retained value can become the rejected continuation");
        let [PreparedResult::Managed(rejected)] = rejected_batch.values.as_slice() else {
            panic!("the CAF entry returns one rejected continuation");
        };
        let rejected = *rejected;
        let payload_batch = machine
            .run_entry_retained(program, ValueId(0), &[], call, realm)
            .expect("a second retained value can become the live payload");
        let [PreparedResult::Managed(payload)] = payload_batch.values.as_slice() else {
            panic!("the CAF entry returns one managed payload");
        };
        let payload = *payload;
        let other = RealmId::fresh();
        assert!(matches!(
            machine.park(
                rejected,
                other,
                Some(payload),
                ParkRequest {
                    principal: PrincipalId::SYSTEM,
                    effect_policy: EffectRunPolicy::SuspendAll,
                    live_payload: LivePayloadPolicy::None,
                    evidence,
                },
            ),
            Err(ExecutionError::UnknownPreparedHandle)
        ));
        assert_eq!(machine.parked_count(), 0);
        assert_eq!(machine.handle_count(), handles_before);
        assert_eq!(
            machine.total_persistent_roots(),
            roots_before,
            "refused parking releases the unclaimed live-payload root"
        );

        let id = machine
            .park(
                continuation,
                realm,
                None,
                ParkRequest {
                    principal: PrincipalId::SYSTEM,
                    effect_policy: EffectRunPolicy::SuspendAll,
                    live_payload: LivePayloadPolicy::None,
                    evidence,
                },
            )
            .expect("a realm-owned handle parks");
        assert_eq!(machine.parked_count(), 1);
        assert_eq!(machine.handle_count(), handles_before - 1);
        assert_eq!(machine.total_persistent_roots(), roots_before - 1);
        assert_eq!(machine.parked_realm(id), Some(realm));
        assert_eq!(machine.parked(id).map(|(_, e)| *e), Some(evidence));
        assert!(
            !machine.release(continuation),
            "the parked continuation is no longer a handle"
        );

        // A collection while parked: the frame is the value's only root.
        machine
            .run_entry(program, ValueId(0), &[], call, realm)
            .expect("an unrelated call collects while the frame is parked");
        assert_eq!(machine.parked_count(), 1);

        let (taken, taken_evidence) = machine.take_parked(id).expect("the frame is taken once");
        assert_eq!(taken_evidence, evidence);
        assert_eq!(machine.parked_count(), 0);
        assert_eq!(machine.handle_count(), handles_before);
        assert_eq!(machine.total_persistent_roots(), roots_before);
        assert_eq!(machine.handle_realm(taken), Some(realm));
        assert!(matches!(
            machine.observe_handle(program, taken, 100),
            Ok(HaskellValue::Con(id, ref fields)) if id == DataConId(900) && fields.is_empty()
        ));
        assert!(matches!(
            machine.take_parked(id),
            Err(ExecutionError::UnknownContinuation(taken_id)) if taken_id == id
        ));

        let again = machine
            .park(
                taken,
                realm,
                None,
                ParkRequest {
                    principal: PrincipalId::SYSTEM,
                    effect_policy: EffectRunPolicy::SuspendAll,
                    live_payload: LivePayloadPolicy::None,
                    evidence,
                },
            )
            .expect("the taken handle parks again");
        assert_eq!(machine.close_realm(realm), (1, 0));
        assert_eq!(machine.parked_count(), 0);
        assert!(machine.parked_realm(again).is_none());
        assert_eq!(machine.handle_count(), handles_before - 1);
        assert_eq!(machine.disposition(), MachineDisposition::Reusable);
    }

    /// Managed construction resolves constructors through the interner and
    /// publishes only a completed root. Unknown constructors and wrong arity
    /// leave the allocation cursor, handle ledger and root counts untouched.
    #[test]
    fn managed_construction_builds_through_the_interner_or_leaves_the_heap_untouched() {
        use crate::prepared_program::AnswerBuildError;
        let (mut machine, program) = machine();
        let realm = RealmId::fresh();
        let handles_before = machine.handle_count();
        let roots_before = machine.total_persistent_roots();
        let cursor_before = machine.vmctx.alloc_ptr;

        machine
            .managed_builder(|mut builder| {
                assert!(matches!(
                    builder.constructor(DataConId(4242), []),
                    Err(ExecutionError::Answer(
                        AnswerBuildError::UnknownConstructor(DataConId(4242))
                    ))
                ));
                assert!(matches!(
                    builder.constructor(DataConId(900), [ManagedField::Scalar([0; 16])]),
                    Err(ExecutionError::Answer(AnswerBuildError::FieldCount {
                        expected: 0,
                        actual: 1,
                        ..
                    }))
                ));
                Ok::<_, ExecutionError>(())
            })
            .expect("managed construction");
        assert_eq!(machine.vmctx.alloc_ptr, cursor_before);
        assert_eq!(machine.handle_count(), handles_before);
        assert_eq!(machine.total_persistent_roots(), roots_before);

        let handle = machine
            .managed_builder(|mut builder| {
                let unit = builder.constructor(DataConId(900), [])?;
                builder.finish(realm, unit)
            })
            .expect("Unit is published");
        assert_eq!(machine.handle_realm(handle), Some(realm));
        assert_eq!(machine.handle_count(), handles_before + 1);
        assert!(matches!(
            machine.observe_handle(program, handle, 100),
            Ok(HaskellValue::Con(id, ref fields)) if id == DataConId(900) && fields.is_empty()
        ));
        // The built value survives a collection like any retained value.
        machine
            .run_entry(
                program,
                ValueId(0),
                &[],
                PreparedCallOptions {
                    observation_budget: 100,
                    collect_before_observation: true,
                },
                realm,
            )
            .expect("an unrelated call collects");
        assert!(matches!(
            machine.observe_handle(program, handle, 100),
            Ok(HaskellValue::Con(id, ref fields)) if id == DataConId(900) && fields.is_empty()
        ));
        assert!(machine.release(handle));
        assert_eq!(machine.handle_count(), handles_before);
        assert_eq!(machine.disposition(), MachineDisposition::Reusable);
    }

    #[test]
    fn active_intrinsic_program_refuses_nesting_and_clears_on_scope_exit() {
        let (machine, program) = machine();
        let compiled = machine.programs.retained[&program].program.get();
        let statics = machine
            .static_catalog
            .as_ref()
            .expect("installed machine has a static catalog")
            .borrow();
        {
            let _active = crate::prepared_program::ActiveIntrinsicScope::new(
                &machine.machine,
                compiled,
                &statics,
                &machine.descriptor_registry,
            )
            .expect("first intrinsic operation owns the invocation scope");
            assert!(matches!(
                crate::prepared_program::ActiveIntrinsicScope::new(
                    &machine.machine,
                    compiled,
                    &statics,
                    &machine.descriptor_registry,
                ),
                Err(ExecutionError::Invariant(
                    "a nested managed intrinsic operation is already active"
                ))
            ));
            assert!(unsafe { machine.machine.active_intrinsic_program() }.is_some());
        }
        assert!(unsafe { machine.machine.active_intrinsic_program() }.is_none());
        crate::prepared_program::ActiveIntrinsicScope::new(
            &machine.machine,
            compiled,
            &statics,
            &machine.descriptor_registry,
        )
        .expect("scope cleanup permits later intrinsic construction");
    }

    /// A constructor with a scalar field observes the field back as its
    /// declared representation. Supplying a node for that scalar field is a
    /// typed reusable failure and publishes no partial result.
    #[test]
    fn managed_scalar_fields_build_and_a_bad_field_remains_reusable() {
        use crate::prepared_program::AnswerBuildError;
        let (mut machine, program) = PreparedMachine::new(
            field_constructor_program(910),
            PreparedMachineOptions {
                nursery_bytes: RunOptions::default().nursery_bytes,
            },
        )
        .expect("prepared machine");
        let realm = RealmId::fresh();
        let handles_before = machine.handle_count();

        let mut bits = [0u8; 16];
        bits[..8].copy_from_slice(&42_i64.to_ne_bytes());
        let handle = machine
            .managed_builder(|mut builder| {
                let good = builder.constructor(DataConId(910), [ManagedField::Scalar(bits)])?;
                builder.finish(realm, good)
            })
            .expect("Field is published");
        assert_eq!(machine.handle_realm(handle), Some(realm));
        assert_eq!(machine.handle_count(), handles_before + 1);
        assert!(matches!(
            machine.observe_handle(program, handle, 100),
            Ok(HaskellValue::Con(id, ref fields))
                if id == DataConId(910)
                    && matches!(
                        fields.as_slice(),
                        [HaskellValue::Lit(tidepool_repr::Literal::LitInt(42))]
                    )
        ));

        let cursor_after_good = machine.vmctx.alloc_ptr;
        let handles_after_good = machine.handle_count();
        let roots_after_good = machine.total_persistent_roots();

        machine
            .managed_builder(|mut builder| {
                let inner = builder.constructor(DataConId(910), [ManagedField::Scalar(bits)])?;
                let owned = builder.constructor(DataConId(910), [ManagedField::Scalar(bits)])?;
                assert!(builder
                    .constructor(
                        DataConId(4242),
                        [ManagedField::Node(owned), ManagedField::Borrow(&inner)]
                    )
                    .is_err());
                assert_eq!(builder.temporary_root_metrics().1, 1);
                assert!(matches!(
                    builder.constructor(DataConId(910), [ManagedField::Node(inner)]),
                    Err(ExecutionError::Answer(AnswerBuildError::Field {
                        host_id: DataConId(910),
                        index: 0,
                        ..
                    }))
                ));
                assert_eq!(builder.temporary_root_metrics().1, 0);
                Ok::<_, ExecutionError>(())
            })
            .expect("managed construction");
        assert!(machine.vmctx.alloc_ptr > cursor_after_good);
        assert_eq!(machine.handle_count(), handles_after_good);
        assert_eq!(machine.total_persistent_roots(), roots_after_good);

        assert!(machine.release(handle));
        assert_eq!(machine.handle_count(), handles_before);
        assert_eq!(machine.disposition(), MachineDisposition::Reusable);
    }

    /// A program declaring a `Text`-shaped constructor (`ByteArray#`, `Int#`
    /// offset, `Int#` length) beside a nullary `Unit` its CAF returns, so a
    /// managed construction can exercise the byte-backed leaf without the program ever
    /// constructing one itself.
    fn text_shaped_program(unit_id: u64, text_id: u64) -> CompiledProgram {
        let mut wire = testing::wire_program();
        wire.signatures[0].results = ResultContract::Returns(vec![RuntimeRep::LiftedRef]);
        wire.constructors.push(ConstructorDecl {
            identity: tidepool_repr::execution_schema::testing::constructor_identity(
                testing::identity("MachineImports", "Unit"),
                testing::identity("MachineImports", "Unit"),
            ),
            host_id: tidepool_repr::DataConId(unit_id),
            result_rep: RuntimeRep::LiftedRef,
            tag: 1,
            family_size: 1,
            field_reps: vec![],
            strict_fields: vec![],
            layout: CheckedLayout {
                fields: vec![],
                alignment: 1,
                payload_size: 0,
                root_mask: vec![],
            },
        });
        wire.constructors.push(ConstructorDecl {
            identity: tidepool_repr::execution_schema::testing::constructor_identity(
                testing::identity("Data.Text.Internal", "Text"),
                testing::identity("Data.Text.Internal", "Text"),
            ),
            host_id: tidepool_repr::DataConId(text_id),
            result_rep: RuntimeRep::LiftedRef,
            tag: 1,
            family_size: 1,
            field_reps: vec![
                RuntimeRep::UnliftedRef,
                RuntimeRep::Int(64),
                RuntimeRep::Int(64),
            ],
            strict_fields: vec![true, true, true],
            layout: CheckedLayout {
                fields: vec![
                    FieldLayout {
                        rep: RuntimeRep::UnliftedRef,
                        offset: 0,
                    },
                    FieldLayout {
                        rep: RuntimeRep::Int(64),
                        offset: 8,
                    },
                    FieldLayout {
                        rep: RuntimeRep::Int(64),
                        offset: 16,
                    },
                ],
                alignment: 8,
                payload_size: 24,
                root_mask: vec![true, false, false],
            },
        });
        wire.expressions.nodes[0] = ExprFrame::Construct {
            constructor: ConstructorId(0),
            fields: vec![],
        };
        let Group::NonRecursive(top) = &mut wire.bindings[0] else {
            unreachable!()
        };
        top.binding.rhs = HeapRhs::Thunk {
            signature: SignatureId(0),
            update: UpdatePolicy::Memoize,
            captures: vec![],
            body: 0,
        };
        let prepared = testing::prepare(wire).expect("text_shaped_program fixture");
        let linked = link_program(prepared, &MachineImports::default())
            .expect("text_shaped_program fixture links");
        CompiledProgram::compile(&linked).expect("text_shaped_program fixture compiles")
    }

    /// A byte-backed managed value allocates its payload only after wrapper
    /// capacity is available and observes back as the bytes it was given. If
    /// a later field fails, the initialized wrapper is unreachable and the
    /// next collection reclaims its payload; the machine remains reusable.
    #[test]
    fn byte_backed_managed_construction_builds_and_failure_is_collectable() {
        use crate::prepared_program::AnswerBuildError;
        let (mut machine, program) = PreparedMachine::new(
            text_shaped_program(920, 921),
            PreparedMachineOptions {
                nursery_bytes: RunOptions::default().nursery_bytes,
            },
        )
        .expect("prepared machine");
        let realm = RealmId::fresh();
        let handles_before = machine.handle_count();
        let roots_before = machine.total_persistent_roots();
        let ledger_before = machine.machine.external_storage_stats();
        let cursor_before = machine.vmctx.alloc_ptr;
        let text = "héllo, wörld".as_bytes().to_vec();
        let int_bits = |value: i64| {
            let mut bits = [0u8; 16];
            bits[..8].copy_from_slice(&value.to_ne_bytes());
            bits
        };
        // A failing later field leaves the initialized byte wrapper
        // unreachable. It publishes no result root; normal collection owns
        // reclamation rather than pretending to roll the nursery cursor back.
        machine
            .managed_builder(|mut builder| {
                let bytes = builder.bytes(&text)?;
                let unit = builder.constructor(DataConId(920), [])?;
                assert!(matches!(
                    builder.constructor(
                        DataConId(921),
                        [
                            ManagedField::Borrow(&bytes),
                            ManagedField::Scalar(int_bits(0)),
                            ManagedField::Borrow(&unit),
                        ],
                    ),
                    Err(ExecutionError::Answer(AnswerBuildError::Field {
                        host_id: DataConId(921),
                        index: 2,
                        ..
                    }))
                ));
                Ok::<_, ExecutionError>(())
            })
            .expect("managed construction");
        assert_eq!(
            machine.machine.external_storage_stats().live_objects,
            ledger_before.live_objects + 1
        );
        assert!(machine.vmctx.alloc_ptr > cursor_before);
        assert_eq!(machine.handle_count(), handles_before);
        assert_eq!(machine.total_persistent_roots(), roots_before);

        machine
            .run_entry(
                program,
                ValueId(0),
                &[],
                PreparedCallOptions {
                    observation_budget: 100,
                    collect_before_observation: true,
                },
                realm,
            )
            .expect("the machine remains usable and collects the refused wrapper");
        assert_eq!(
            machine.machine.external_storage_stats().live_objects,
            ledger_before.live_objects
        );

        let handle = machine
            .managed_builder(|mut builder| {
                let bytes = builder.bytes(&text)?;
                let root = builder.constructor(
                    DataConId(921),
                    [
                        ManagedField::Borrow(&bytes),
                        ManagedField::Scalar(int_bits(0)),
                        ManagedField::Scalar(int_bits(text.len() as i64)),
                    ],
                )?;
                builder.finish(realm, root)
            })
            .expect("Text is published");
        assert_eq!(
            machine.machine.external_storage_stats().live_objects,
            ledger_before.live_objects + 1
        );
        assert_eq!(machine.handle_count(), handles_before + 1);
        let observed = |machine: &mut PreparedMachine<'_>| {
            matches!(
                machine.observe_handle(program, handle, 1_000),
                Ok(HaskellValue::Con(id, ref fields))
                    if id == DataConId(921)
                        && matches!(
                            fields.as_slice(),
                            [
                                HaskellValue::Lit(tidepool_repr::Literal::LitByteArray(bytes)),
                                HaskellValue::Lit(tidepool_repr::Literal::LitInt(0)),
                                HaskellValue::Lit(tidepool_repr::Literal::LitInt(len)),
                            ] if *bytes == text && *len == text.len() as i64
                        )
            )
        };
        assert!(
            observed(&mut machine),
            "the built Text observes as its bytes"
        );
        machine
            .run_entry(
                program,
                ValueId(0),
                &[],
                PreparedCallOptions {
                    observation_budget: 100,
                    collect_before_observation: true,
                },
                realm,
            )
            .expect("an unrelated call collects");
        assert!(
            observed(&mut machine),
            "the built Text survives a collection"
        );

        assert!(machine.release(handle));
        assert_eq!(machine.handle_count(), handles_before);
        assert_eq!(machine.disposition(), MachineDisposition::Reusable);
    }

    /// Compile a fixture as the first program of a fresh machine
    /// (`PreparedMachine::new` adopts its externals into the machine-wide
    /// interner).
    fn first(linked: &tidepool_repr::execution_schema::LinkedProgram) -> CompiledProgram {
        CompiledProgram::compile(linked).expect("first program compiles")
    }

    /// Compile a fixture against an existing machine's interner and install
    /// it as a later program. Every second-and-later install must go
    /// through `compile_for_install` so its externals are the machine's.
    fn install_linked(
        machine: &mut PreparedMachine<'_>,
        linked: &tidepool_repr::execution_schema::LinkedProgram,
        imports: ImportBindings,
    ) -> Result<ProgramId, ExecutionError> {
        let compiled = machine
            .compile_for_install(linked)
            .expect("program compiles for install");
        machine.install_program(compiled, imports)
    }

    /// The same program `machine()` installs, as a linked program a later
    /// install compiles against the machine's interner: a memoized CAF whose
    /// top is a thunk (an owned header) returning the shared `Unit`.
    fn unit_thunk_linked() -> tidepool_repr::execution_schema::LinkedProgram {
        let mut wire = testing::wire_program();
        wire.signatures[0].results = ResultContract::Returns(vec![RuntimeRep::LiftedRef]);
        wire.constructors.push(ConstructorDecl {
            identity: tidepool_repr::execution_schema::testing::constructor_identity(
                testing::identity("W5", "Unit"),
                testing::identity("W5", "Unit"),
            ),
            host_id: tidepool_repr::DataConId(900),
            result_rep: RuntimeRep::LiftedRef,
            tag: 1,
            family_size: 1,
            field_reps: vec![],
            strict_fields: vec![],
            layout: CheckedLayout {
                fields: vec![],
                alignment: 1,
                payload_size: 0,
                root_mask: vec![],
            },
        });
        wire.expressions.nodes[0] = ExprFrame::Construct {
            constructor: ConstructorId(0),
            fields: vec![],
        };
        let Group::NonRecursive(top) = &mut wire.bindings[0] else {
            unreachable!()
        };
        top.binding.rhs = HeapRhs::Thunk {
            signature: SignatureId(0),
            update: UpdatePolicy::Memoize,
            captures: vec![],
            body: 0,
        };
        link_program(
            testing::prepare(wire).expect("unit thunk fixture"),
            &MachineImports::default(),
        )
        .expect("unit thunk fixture links")
    }

    #[test]
    fn shared_image_retirement_batch_preserves_a_retained_instance() {
        let image = Arc::new(caf_program(0, false, UpdatePolicy::Memoize));
        let weak = Arc::downgrade(&image);
        let (mut machine, first) = PreparedMachine::new_shared(
            Arc::clone(&image),
            PreparedMachineOptions {
                nursery_bytes: RunOptions::default().nursery_bytes,
            },
        )
        .unwrap();
        let survivor = machine
            .install_shared(Arc::clone(&image), ImportBindings::new())
            .unwrap();
        let last = machine
            .install_shared(image, ImportBindings::new())
            .unwrap();
        let capture = machine.retain_top(survivor, ValueId(0)).unwrap();
        let call = PreparedCallOptions {
            observation_budget: 100,
            collect_before_observation: false,
        };
        for program in [first, last] {
            machine
                .run_entry(program, ValueId(0), &[], call, RealmId::ROOT)
                .unwrap();
        }
        let receipt = machine.collect_major(machine.quiesce().unwrap()).unwrap();
        assert_eq!(receipt.programs, vec![first, last]);
        assert!(receipt.deferred.is_empty());
        assert_eq!(machine.residency().programs, 1);
        let result = machine
            .run_entry(survivor, ValueId(0), &[], call, RealmId::ROOT)
            .unwrap();
        assert!(matches!(result.values.as_slice(),
            [HaskellValue::Con(id, fields)] if *id == DataConId(900) && fields.is_empty()));
        assert!(weak.upgrade().is_some());
        assert!(machine.release(capture));
        let receipt = machine.collect_major(machine.quiesce().unwrap()).unwrap();
        assert_eq!(receipt.programs, vec![survivor]);
        assert_eq!(machine.residency().programs, 0);
        assert!(weak.upgrade().is_none());
        assert_eq!(machine.disposition(), MachineDisposition::Reusable);
    }

    /// Bounded residency (lifetime contract, first slice): install a program
    /// per iteration, retain its top (a thunk: an owned header, so the handle
    /// keeps the program live), run it, release the previous iteration's
    /// handle, retain one host-built heap value in place of the previous
    /// one, quiesce and collect. Exactly the previous program retires each
    /// time, every residency counter is flat, and the compacted prepared
    /// old-space bytes are flat after one warm-up cycle, so repeated
    /// turns far beyond any fixed slot budget leave a bounded machine. The
    /// surviving handle still observes at the end.
    #[test]
    fn repeated_installs_retire_and_keep_residency_flat() {
        // 2,000 cycles run in the ordinary suite; the contract's 10,000 is
        // the same loop with `TIDEPOOL_RESIDENCY_ITERATIONS=10000`.
        let iterations = std::env::var("TIDEPOOL_RESIDENCY_ITERATIONS")
            .ok()
            .and_then(|value| value.parse().ok())
            .unwrap_or(2_000_usize);
        let (mut machine, first) = machine();
        let call = PreparedCallOptions {
            observation_budget: 100,
            collect_before_observation: false,
        };
        let mut previous = machine
            .retain_top(first, ValueId(0))
            .expect("retain the first top");
        let mut latest = first;
        // Prepared old-space bytes join the flat check: each collection
        // compacts the descriptor arenas down to the live objects, so the
        // figure is the same after warm-up as every other counter.
        let mut baseline: Option<(ResidencyCounts, usize)> = None;
        let mut old_bytes: Option<usize> = None;
        let mut answer_handle: Option<PreparedHandle> = None;
        for iteration in 0..iterations {
            let compiled = machine
                .compile_for_install(&unit_thunk_linked())
                .expect("the shared Unit compiles against the machine interner");
            let program = machine
                .install_program(compiled, ImportBindings::new())
                .expect("install");
            let handle = machine
                .retain_top(program, ValueId(0))
                .expect("retain the new top");
            machine
                .run_entry(program, ValueId(0), &[], call, RealmId::ROOT)
                .expect("the new program runs");
            assert!(machine.release(previous));
            previous = handle;
            // One heap value retained per turn, the previous turn's released:
            // without compaction its promotion arena would accumulate.
            let answer = machine
                .managed_builder(|mut builder| {
                    let unit = builder.constructor(DataConId(900), [])?;
                    builder.finish(RealmId::ROOT, unit)
                })
                .expect("the Unit value is retained");
            if let Some(stale) = answer_handle.replace(answer) {
                assert!(machine.release(stale));
            }
            let token = machine.quiesce().expect("quiescent between calls");
            let receipt = machine.collect_major(token).expect("major collection");
            assert_eq!(
                receipt.programs,
                vec![latest],
                "iteration {iteration}: exactly the released program retires"
            );
            assert!(machine.old_space.prepared_arenas.len() <= 1);
            latest = program;
            let counts = machine.residency();
            assert_eq!(counts.programs, 1);
            match baseline {
                None => baseline = Some((counts, machine.descriptors.len())),
                Some(baseline) => assert_eq!(
                    (counts, machine.descriptors.len()),
                    baseline,
                    "iteration {iteration}"
                ),
            }
            // Retiring blocks are detached before compaction, so a retiring
            // program's objects leave in the same collection: bytes are flat
            // from the first cycle on.
            match old_bytes {
                None => {
                    assert!(receipt.old_bytes > 0, "the latest answer stays retained");
                    old_bytes = Some(receipt.old_bytes);
                }
                Some(old_bytes) => {
                    assert_eq!(receipt.old_bytes, old_bytes, "iteration {iteration}");
                }
            }
            assert!(receipt.deferred.is_empty(), "iteration {iteration}");
        }
        assert!(matches!(
            machine.observe_handle(latest, previous, 100),
            Ok(HaskellValue::Con(id, ref fields)) if id == DataConId(900) && fields.is_empty()
        ));
        assert!(machine.release(previous));
        assert!(machine.release(answer_handle.expect("the loop ran")));
        assert_eq!(machine.disposition(), MachineDisposition::Reusable);
    }

    /// A retained boxed-array payload can outlive its heap wrapper. Its
    /// element remains a collector root after every handle to the selected
    /// program is gone, including when the element bypasses the nursery.
    fn check_remembered_target(compiled: CompiledProgram, value: ValueId) {
        let image = Arc::new(compiled);
        let (mut machine, keeper) = PreparedMachine::new_shared(
            Arc::clone(&image),
            PreparedMachineOptions {
                nursery_bytes: RunOptions::default().nursery_bytes,
            },
        )
        .unwrap();
        machine.pin(keeper).unwrap();
        let baseline = machine.residency();
        let deferred = machine
            .install_shared(Arc::clone(&image), ImportBindings::new())
            .unwrap();
        let garbage = machine
            .install_shared(image, ImportBindings::new())
            .unwrap();
        let target = machine.retain_top(deferred, value).unwrap();
        let pointer = machine.handle_current_pointer(target).unwrap() as *mut u8;
        check_slot_lifetime(&mut machine, target, pointer, deferred, garbage);
        assert_eq!(machine.residency(), baseline);
    }

    fn check_slot_lifetime(
        machine: &mut PreparedMachine<'_>,
        target: PreparedHandle,
        pointer: *mut u8,
        deferred: ProgramId,
        garbage: ProgramId,
    ) {
        use tidepool_heap::external_storage::ExternalStorageKind::BoxedArray;

        let retained_bytes = machine.old_bytes_live();
        let payload = machine
            .machine
            .allocate_external_storage(BoxedArray, 1)
            .unwrap();
        machine
            .machine
            .store_external_element(payload, 0, pointer)
            .unwrap();
        machine
            .machine
            .retain_external_payloads(&[(payload as usize, BoxedArray)])
            .unwrap();
        assert!(machine.release(target));

        let first = machine.collect_major(machine.quiesce().unwrap()).unwrap();
        let second = machine.collect_major(machine.quiesce().unwrap());
        assert!(second.is_ok(), "after {first:?}, got {second:?}");
        let second = second.unwrap();
        assert_eq!(first.programs, [garbage]);
        assert_eq!(first.deferred, [deferred]);
        assert_eq!(first.old_bytes, retained_bytes);
        assert!(second.programs.is_empty());
        assert_eq!(second.deferred, [deferred]);
        assert_eq!(second.old_bytes, retained_bytes);
        assert!(machine.top_words(deferred).iter().all(|word| *word == 0));

        machine
            .machine
            .store_external_element(payload, 0, std::ptr::null_mut())
            .unwrap();
        let receipt = machine.collect_major(machine.quiesce().unwrap()).unwrap();
        assert_eq!(receipt.programs, [deferred]);
        assert!(receipt.deferred.is_empty());
        assert_eq!(receipt.old_bytes, 0);
        machine.collect_major(machine.quiesce().unwrap()).unwrap();
    }

    #[test]
    fn remembered_old_thunk_defers_metadata_until_slot_clears() {
        check_remembered_target(thunk_to_closure_program(), ValueId(0));
    }

    #[test]
    fn metadata_retained_for_remembered_slots_cannot_supply_a_parcel_installation() {
        use tidepool_heap::external_storage::ExternalStorageKind::BoxedArray;
        let image = Arc::new(managed_roundtrip_program());
        let (mut machine, program) = PreparedMachine::new_shared(
            image,
            PreparedMachineOptions {
                nursery_bytes: RunOptions::default().nursery_bytes,
            },
        )
        .unwrap();
        let handle = machine.retain_top(program, ValueId(1)).unwrap();
        let parcel = machine.export_parcel(handle).unwrap();
        let retry = machine.export_parcel(handle).unwrap();
        assert!(parcel
            .images()
            .iter()
            .any(|image| image.names_instance(&machine.programs.retained[&program].instance)));
        let pointer = machine.handle_current_pointer(handle).unwrap() as *mut u8;
        let payload = machine
            .machine
            .allocate_external_storage(BoxedArray, 1)
            .unwrap();
        machine
            .machine
            .store_external_element(payload, 0, pointer)
            .unwrap();
        machine
            .machine
            .retain_external_payloads(&[(payload as usize, BoxedArray)])
            .unwrap();
        assert!(machine.release(handle));
        let receipt = machine.collect_major(machine.quiesce().unwrap()).unwrap();
        assert_eq!(receipt.deferred, [program]);
        assert!(machine.top_words(program).iter().all(|word| *word == 0));
        let before = machine.residency();
        let call = PreparedCallOptions {
            observation_budget: 100,
            collect_before_observation: false,
        };
        for result in [
            machine.import_parcel(parcel, RealmId::ROOT).map(drop),
            machine.pin(program),
            machine.retain_top(program, ValueId(1)).map(drop),
            machine
                .run_entry(program, ValueId(0), &[], call, RealmId::ROOT)
                .map(drop),
            machine
                .run_entry_retained(program, ValueId(0), &[], call, RealmId::ROOT)
                .map(drop),
        ] {
            assert!(
                matches!(result, Err(ExecutionError::DetachedProgram(id)) if id == program),
                "{result:?}"
            );
        }
        assert_eq!(machine.residency(), before);
        machine
            .machine
            .store_external_element(payload, 0, std::ptr::null_mut())
            .unwrap();
        let receipt = machine.collect_major(machine.quiesce().unwrap()).unwrap();
        assert_eq!(receipt.programs, [program]);
        let restored = machine.import_parcel(retry, RealmId::ROOT).unwrap();
        assert_eq!(restored.programs.len(), 1);
        assert_ne!(restored.programs[0].0, program);
        assert!(machine.release(restored.value));
    }

    #[test]
    fn remembered_static_function_defers_metadata_until_slot_clears() {
        check_remembered_target(managed_roundtrip_program(), ValueId(1));
    }

    /// A retained array's slot is a remembered root for ordinary collections,
    /// even when no handle, frame or pin reaches the array during program mark.
    /// Its nursery wrapper has a shared constructor, while the old thunk it
    /// captures still needs its program. Only that program should be deferred.
    #[test]
    fn remembered_nursery_wrapper_defers_its_old_thunk_owner_until_slot_clears() {
        let image = Arc::new(thunk_to_closure_program());
        let (mut machine, keeper) = PreparedMachine::new_shared(
            Arc::clone(&image),
            PreparedMachineOptions {
                nursery_bytes: RunOptions::default().nursery_bytes,
            },
        )
        .unwrap();
        machine.pin(keeper).unwrap();
        let deferred = machine
            .install_shared(image, ImportBindings::new())
            .unwrap();
        let thunk = machine.retain_top(deferred, ValueId(0)).unwrap();
        let retained_bytes = machine.old_bytes_live();
        assert!(retained_bytes > 0);
        let identity = thunk_to_closure_identity();
        let mut imports = ImportBindings::new();
        imports.insert(identity.clone(), thunk);
        let holder = install_linked(
            &mut machine,
            &direct_import_caller_program_with_heap_top(identity, true),
            imports,
        )
        .unwrap();
        let installed = &machine.programs.retained[&holder];
        let slot = installed.program.get().top_slots[&ValueId(50)];
        let wrapper = installed.roots.read(slot).unwrap() as *mut u8;
        check_slot_lifetime(&mut machine, thunk, wrapper, deferred, holder);
        assert_eq!(machine.residency().programs, 1);
    }

    /// Retirement drops a program's nursery objects before its descriptors
    /// (contract decision 7): forcing A's CAF leaves its closure `f` -- a
    /// header A owns -- in the nursery, reachable only through A's root
    /// block. With no handle, frame or pin, a major collection retires A;
    /// the next ordinary collection validates every nursery allocation start
    /// against the installed descriptor space, so an `f` left behind would
    /// be an unknown descriptor and latch the machine.
    #[test]
    fn a_retired_programs_nursery_objects_leave_before_its_descriptors() {
        let (mut machine, program_a) = PreparedMachine::new(
            thunk_to_closure_program(),
            PreparedMachineOptions {
                nursery_bytes: RunOptions::default().nursery_bytes,
            },
        )
        .expect("A installs");
        let program_b = install_linked(&mut machine, &unit_thunk_linked(), ImportBindings::new())
            .expect("B installs");
        machine.pin(program_b).expect("B is installed");
        let quiet = PreparedCallOptions {
            observation_budget: RunOptions::default().observation_budget,
            collect_before_observation: false,
        };
        // A closure observes to the reserved closure sentinel, not a data
        // `HaskellValue`, so this `run_entry` (a non-retained observe: no handle is
        // minted for its result) leaves NOTHING rooting `f` once the call
        // returns -- the same orphaned-nursery-object setup the refusal used
        // to produce, now reached via a successful sentinel observation
        // instead of an `ObservationFailure`.
        assert!(matches!(
            machine.run_entry(program_a, ValueId(0), &[], quiet, RealmId::ROOT),
            Ok(ref result) if matches!(
                result.values.as_slice(),
                [HaskellValue::Con(id, fields)]
                    if *id == crate::observation::CLOSURE_SENTINEL && fields.is_empty()
            )
        ));
        assert_eq!(machine.disposition(), MachineDisposition::Reusable);
        assert_eq!(machine.handle_count(), 0);

        let token = machine.quiesce().expect("quiescent");
        let receipt = machine.collect_major(token).expect("major collection");
        assert_eq!(receipt.programs, vec![program_a], "{receipt:?}");
        assert!(receipt.deferred.is_empty(), "{receipt:?}");

        let collecting = PreparedCallOptions {
            collect_before_observation: true,
            ..quiet
        };
        machine
            .run_entry(program_b, ValueId(0), &[], collecting, RealmId::ROOT)
            .expect("an ordinary collection after A's retirement succeeds");
        assert_eq!(machine.disposition(), MachineDisposition::Reusable);
        let token = machine.quiesce().expect("still quiescent and reusable");
        let receipt = machine
            .collect_major(token)
            .expect("second major collection");
        assert!(receipt.programs.is_empty(), "B is pinned: {receipt:?}");
        assert_eq!(machine.disposition(), MachineDisposition::Reusable);
    }

    /// A program whose only top is a byte literal: its root block holds a
    /// raw address into its literal pool, not a managed reference.
    fn byte_top_program() -> CompiledProgram {
        let mut wire = testing::wire_program();
        wire.signatures[0].results = ResultContract::Returns(vec![RuntimeRep::Address]);
        wire.expressions.nodes[0] = ExprFrame::Return(vec![Atom::Ref(ValueRef::Local(ValueId(1)))]);
        wire.bindings.push(Group::NonRecursive(TopBinding {
            identity: testing::identity("MachineBytes", "bytes"),
            binding: HeapBinding {
                id: ValueId(1),
                rhs: HeapRhs::Bytes(b"residency".to_vec()),
            },
        }));
        let linked = link_program(
            testing::prepare(wire).expect("byte-top fixture"),
            &MachineImports::default(),
        )
        .expect("byte-top fixture links");
        let program = CompiledProgram::compile(&linked).expect("byte-top fixture compiles");
        assert!(!program.byte_tops.is_empty());
        program
    }

    /// Turns on a machine that ends each one with zero handles: a
    /// byte-pinned program's block (a raw literal address among its words)
    /// is marked every collection without being mistaken for a managed
    /// reference, and a turn that retires every other program -- the table
    /// then holding only the byte-pinned one, or nothing at all -- leaves a
    /// heap the next install extends rather than recreates.
    #[test]
    fn zero_handle_turns_collect_and_reinstall() {
        let call = PreparedCallOptions {
            observation_budget: 100,
            collect_before_observation: false,
        };
        let turn = |machine: &mut PreparedMachine<'static>, program, label: &str| {
            let batch = machine
                .run_entry_retained(program, ValueId(0), &[], call, RealmId::ROOT)
                .unwrap_or_else(|error| panic!("{label}: runs: {error:?}"));
            for value in batch.values {
                if let PreparedResult::Managed(handle) = value {
                    assert!(machine.release(handle));
                }
            }
            assert_eq!(machine.handle_count(), 0);
            let token = machine.quiesce().expect("quiescent");
            let receipt = machine
                .collect_major(token)
                .unwrap_or_else(|error| panic!("{label}: major collection: {error:?}"));
            assert_eq!(receipt.programs, vec![program], "{label}");
            assert!(receipt.deferred.is_empty(), "{label}");
        };

        // Every program retires: the table empties under a live heap.
        let (mut machine, first) = machine();
        turn(&mut machine, first, "first, alone");
        for index in 0..3 {
            let program = install_linked(&mut machine, &unit_thunk_linked(), ImportBindings::new())
                .expect("installs into the emptied table");
            turn(&mut machine, program, &format!("empty table, turn {index}"));
        }
        assert_eq!(machine.residency().programs, 0);
    }

    /// A program whose only top is a byte literal retires by ordinary
    /// reachability, exactly like any other program with no live root: its
    /// own literal storage is no longer a liveness edge (see
    /// `PreparedMachine::mark_live_programs`'s doc). The literal content
    /// itself stays resolvable through the machine's one permanent pool for
    /// the rest of the machine's life, regardless of whether the program
    /// that first interned it is still installed.
    #[test]
    fn byte_top_program_retires_and_its_literal_stays_resolvable() {
        let program = byte_top_program();
        let address = program
            .byte_tops
            .values()
            .next()
            .expect("byte_top_program has one byte top")
            .as_ptr() as usize;
        let (mut machine, id) = PreparedMachine::new(
            program,
            PreparedMachineOptions {
                nursery_bytes: RunOptions::default().nursery_bytes,
            },
        )
        .expect("byte-top program installs");
        let token = machine.quiesce().expect("quiescent after install");
        let receipt = machine.collect_major(token).expect("major collection");
        assert_eq!(
            receipt.programs,
            vec![id],
            "nothing references the byte-top program's own top, so it retires"
        );
        assert!(machine.programs.retained.is_empty());
        assert_eq!(
            machine
                .machine
                .resolve_literal_bytes(|pool| pool.read_range(address, 9).map(<[u8]>::to_vec)),
            Some(b"residency".to_vec()),
            "the literal stays resolvable through the permanent pool after retirement"
        );
    }

    /// Two programs that each declare the same literal content compile
    /// against the same address (`compile_for_install` resolves every
    /// literal against the machine's live pool); retiring the first leaves
    /// the second's reads of that same address valid.
    #[test]
    fn shared_literal_content_gets_one_address_across_programs() {
        let (mut machine, first) = PreparedMachine::new(
            byte_top_program(),
            PreparedMachineOptions {
                nursery_bytes: RunOptions::default().nursery_bytes,
            },
        )
        .expect("first byte-top program installs");
        let first_address = machine
            .programs
            .retained
            .get(&first)
            .expect("just installed")
            .program
            .get()
            .byte_tops
            .values()
            .next()
            .expect("byte_top_program has one byte top")
            .as_ptr() as usize;

        let linked = link_program(
            testing::prepare({
                let mut wire = testing::wire_program();
                wire.signatures[0].results = ResultContract::Returns(vec![RuntimeRep::Address]);
                wire.expressions.nodes[0] =
                    ExprFrame::Return(vec![Atom::Ref(ValueRef::Local(ValueId(1)))]);
                wire.bindings.push(Group::NonRecursive(TopBinding {
                    identity: testing::identity("MachineBytesTwo", "bytes"),
                    binding: HeapBinding {
                        id: ValueId(1),
                        rhs: HeapRhs::Bytes(b"residency".to_vec()),
                    },
                }));
                wire
            })
            .expect("second byte-top fixture"),
            &MachineImports::default(),
        )
        .expect("second byte-top fixture links");
        let compiled = machine
            .compile_for_install(&linked)
            .expect("second byte-top program compiles against the machine pool");
        let second_address = compiled
            .byte_tops
            .values()
            .next()
            .expect("second byte_top program has one byte top")
            .as_ptr() as usize;
        assert_eq!(
            first_address, second_address,
            "identical literal content resolves to the same interned address"
        );
        let second = machine
            .install_program(compiled, ImportBindings::new())
            .expect("second byte-top program installs");
        // Pin the second program so it survives the collection below: its
        // own top is a raw literal address, not a heap reference, so (like
        // the first program) nothing else marks it live -- the pin isolates
        // this test to the one fact under test, that retiring `first` does
        // not disturb `second`'s interned address.
        machine.pin(second).expect("pin second");

        // Retiring the first program leaves the second's own reads of the
        // same address valid: the pool is permanent, not owned per-program.
        let token = machine.quiesce().expect("quiescent");
        let receipt = machine.collect_major(token).expect("major collection");
        assert_eq!(receipt.programs, vec![first]);
        assert!(machine.programs.retained.contains_key(&second));
        assert_eq!(
            machine.machine.resolve_literal_bytes(|pool| pool
                .read_range(second_address, 9)
                .map(<[u8]>::to_vec)),
            Some(b"residency".to_vec())
        );
    }

    /// A program declaring a nullary `Unit` (its CAF's result) and a
    /// one-field `Box a`, so managed construction can build a nested value graph.
    pub(super) fn boxed_shape_program(unit_id: u64, box_id: u64) -> CompiledProgram {
        let mut wire = testing::wire_program();
        wire.signatures[0].results = ResultContract::Returns(vec![RuntimeRep::LiftedRef]);
        wire.constructors.push(ConstructorDecl {
            identity: tidepool_repr::execution_schema::testing::constructor_identity(
                testing::identity("MachineCompaction", "Unit"),
                testing::identity("MachineCompaction", "Unit"),
            ),
            host_id: DataConId(unit_id),
            result_rep: RuntimeRep::LiftedRef,
            tag: 1,
            family_size: 1,
            field_reps: vec![],
            strict_fields: vec![],
            layout: CheckedLayout {
                fields: vec![],
                alignment: 1,
                payload_size: 0,
                root_mask: vec![],
            },
        });
        wire.constructors.push(ConstructorDecl {
            identity: tidepool_repr::execution_schema::testing::constructor_identity(
                testing::identity("MachineCompaction", "Box"),
                testing::identity("MachineCompaction", "Box"),
            ),
            host_id: DataConId(box_id),
            result_rep: RuntimeRep::LiftedRef,
            tag: 1,
            family_size: 1,
            field_reps: vec![RuntimeRep::LiftedRef],
            strict_fields: vec![false],
            layout: CheckedLayout {
                fields: vec![FieldLayout {
                    rep: RuntimeRep::LiftedRef,
                    offset: 0,
                }],
                alignment: 8,
                payload_size: 8,
                root_mask: vec![true],
            },
        });
        wire.constructors.push(ConstructorDecl {
            identity: tidepool_repr::execution_schema::testing::constructor_identity(
                testing::identity("MachineCompaction", "Pair"),
                testing::identity("MachineCompaction", "Pair"),
            ),
            host_id: DataConId(932),
            result_rep: RuntimeRep::LiftedRef,
            tag: 1,
            family_size: 1,
            field_reps: vec![RuntimeRep::LiftedRef, RuntimeRep::LiftedRef],
            strict_fields: vec![false, false],
            layout: CheckedLayout {
                fields: vec![
                    FieldLayout {
                        rep: RuntimeRep::LiftedRef,
                        offset: 0,
                    },
                    FieldLayout {
                        rep: RuntimeRep::LiftedRef,
                        offset: 8,
                    },
                ],
                alignment: 8,
                payload_size: 16,
                root_mask: vec![true, true],
            },
        });
        wire.expressions.nodes[0] = ExprFrame::Construct {
            constructor: ConstructorId(0),
            fields: vec![],
        };
        let Group::NonRecursive(top) = &mut wire.bindings[0] else {
            unreachable!()
        };
        top.binding.rhs = HeapRhs::Thunk {
            signature: SignatureId(0),
            update: UpdatePolicy::Memoize,
            captures: vec![],
            body: 0,
        };
        let prepared = testing::prepare(wire).expect("boxed_shape_program fixture");
        let linked = link_program(prepared, &MachineImports::default())
            .expect("boxed_shape_program fixture links");
        CompiledProgram::compile(&linked).expect("boxed_shape_program fixture compiles")
    }

    fn build_boxed(
        machine: &mut PreparedMachine<'_>,
        realm: RealmId,
        depth: usize,
        unit_id: u64,
        box_id: u64,
    ) -> Result<PreparedHandle, ExecutionError> {
        machine.managed_builder(|mut builder| {
            let mut node = builder.constructor(DataConId(unit_id), [])?;
            for _ in 0..depth {
                node = builder.constructor(DataConId(box_id), [ManagedField::Node(node)])?;
            }
            builder.finish(realm, node)
        })
    }

    #[test]
    fn consuming_tree_fields_keep_only_the_live_frontier_rooted() {
        let (mut machine, _) = PreparedMachine::new(
            boxed_shape_program(930, 931),
            PreparedMachineOptions { nursery_bytes: 256 },
        )
        .expect("prepared machine");
        machine
            .managed_builder(|mut builder| {
                let mut node = builder.constructor(DataConId(930), [])?;
                for _ in 0..200 {
                    node = builder.constructor(DataConId(931), [ManagedField::Node(node)])?;
                }
                let (chunks, active) = builder.temporary_root_metrics();
                assert_eq!(active, 1, "consumed children leave the active root set");
                assert_eq!(chunks, 1, "one stable chunk serves the whole tree");
                Ok::<_, ExecutionError>(())
            })
            .expect("managed construction");
        assert_eq!(machine.machine.rust_roots_len(), 0);
    }

    /// The nesting depth of an observed `boxed` value, `None` for any other
    /// shape.
    fn boxed_depth(value: &HaskellValue, unit_id: u64, box_id: u64) -> Option<usize> {
        match value {
            HaskellValue::Con(id, fields) if *id == DataConId(unit_id) && fields.is_empty() => {
                Some(0)
            }
            HaskellValue::Con(id, fields) if *id == DataConId(box_id) => match fields.as_slice() {
                [inner] => boxed_depth(inner, unit_id, box_id).map(|depth| depth + 1),
                _ => None,
            },
            _ => None,
        }
    }

    /// Incremental managed construction roots each completed child before it
    /// asks the collector for the next object's space. The complete graph is
    /// deliberately much larger than this nursery; the old contiguous-span
    /// builder refused it as `TooLarge`.
    #[test]
    fn a_managed_value_larger_than_the_nursery_builds_across_collections() {
        let (mut machine, program) = PreparedMachine::new(
            boxed_shape_program(930, 931),
            PreparedMachineOptions { nursery_bytes: 256 },
        )
        .expect("prepared machine");
        let realm = RealmId::fresh();
        let handle = build_boxed(&mut machine, realm, 100, 930, 931)
            .expect("incremental construction spans nursery collections");
        let observed = machine
            .observe_handle(program, handle, 1_000)
            .expect("the incrementally built answer observes");
        assert_eq!(boxed_depth(&observed, 930, 931), Some(100));
        assert!(machine.release(handle));
        assert_eq!(machine.disposition(), MachineDisposition::Reusable);
    }

    #[test]
    fn a_stale_handle_field_is_rejected_without_publishing_a_root() {
        use crate::prepared_program::AnswerBuildError;

        let (mut machine, _) = PreparedMachine::new(
            boxed_shape_program(930, 931),
            PreparedMachineOptions {
                nursery_bytes: RunOptions::default().nursery_bytes,
            },
        )
        .expect("prepared machine");
        let stale = build_boxed(&mut machine, RealmId::ROOT, 0, 930, 931).expect("Unit builds");
        assert!(machine.release(stale));
        let handles_before = machine.handle_count();

        machine
            .managed_builder(|mut builder| {
                assert!(matches!(
                    builder.constructor(DataConId(931), [ManagedField::Handle(stale)]),
                    Err(ExecutionError::Answer(AnswerBuildError::UnknownHandle))
                ));
                assert_eq!(
                    builder.temporary_root_metrics().1,
                    0,
                    "failed publication releases its temporary root"
                );
                Ok::<_, ExecutionError>(())
            })
            .expect("managed construction");
        assert_eq!(machine.handle_count(), handles_before);
        assert_eq!(machine.disposition(), MachineDisposition::Reusable);
    }

    /// `old_bytes_live` reads live promoted bytes without needing a major
    /// collection first: `ManagedBuilder::finish` retains its result in old
    /// space, so the accessor grows between two builds with no
    /// `collect_major` in between -- the property `PreparedEngine`'s
    /// amortization trigger (`tidepool/runtime/src/session/prepared.rs`,
    /// `major_collection_due`) depends on to see promotion between installs,
    /// not only at collection boundaries. It also matches the exact figure
    /// `collect_major` later reports as `RetirementReceipt::old_bytes` for
    /// the same still-reachable graph.
    #[test]
    fn old_bytes_live_grows_with_each_retained_build_before_any_collection() {
        let (mut machine, program) = PreparedMachine::new(
            boxed_shape_program(930, 931),
            PreparedMachineOptions {
                nursery_bytes: RunOptions::default().nursery_bytes,
            },
        )
        .expect("prepared machine");
        machine.pin(program).expect("installed");
        assert_eq!(machine.old_bytes_live(), 0, "nothing retained yet");

        let realm = RealmId::fresh();
        let small = build_boxed(&mut machine, realm, 1, 930, 931).expect("small graph builds");
        let after_small = machine.old_bytes_live();
        assert!(after_small > 0, "the retained graph is live old-space");
        assert_eq!(after_small, machine.old_space.prepared_bytes_used());

        let large = build_boxed(&mut machine, realm, 5, 930, 931).expect("larger graph builds");
        let after_large = machine.old_bytes_live();
        assert!(
            after_large > after_small,
            "a second retained build grows the live figure with no collection yet: \
             {after_small} then {after_large}"
        );

        let token = machine.quiesce().expect("quiescent");
        let receipt = machine.collect_major(token).expect("major collection");
        assert_eq!(
            receipt.old_bytes,
            machine.old_bytes_live(),
            "the live accessor agrees with the collection's own reported figure"
        );
        assert!(machine.release(small));
        assert!(machine.release(large));
    }

    /// Slice 1c: a value graph reached from two handles (the outer value and
    /// a handle to its field) compacts to ONE copy. The released graph
    /// beside it is reclaimed, `old_bytes` is exactly the surviving graph's
    /// extent, both handles observe their values, and the field handle still
    /// aliases the outer value's field.
    #[test]
    fn a_value_graph_shared_by_two_handles_compacts_to_one_copy() {
        let (mut machine, program) = PreparedMachine::new(
            boxed_shape_program(930, 931),
            PreparedMachineOptions {
                nursery_bytes: RunOptions::default().nursery_bytes,
            },
        )
        .expect("prepared machine");
        // Interned constructors own no program; the pin keeps the program
        // the observations below force through.
        machine.pin(program).expect("installed");
        let realm = RealmId::fresh();
        let outer = build_boxed(&mut machine, realm, 3, 930, 931).expect("the shared graph builds");
        let one_copy = machine.old_space.prepared_bytes_used();
        assert!(one_copy > 0, "the built graph is retained in old space");
        let garbage =
            build_boxed(&mut machine, realm, 2, 930, 931).expect("the discarded graph builds");
        assert!(machine.release(garbage));
        let PreparedOuter::Constructor { fields, .. } = machine
            .inspect_outer(outer, realm)
            .expect("the outer box inspects");
        let [PreparedResult::Managed(inner)] = fields.as_slice() else {
            panic!("a box has one managed field");
        };
        let inner = *inner;
        let arenas_before = machine.old_space.prepared_arenas.len();
        assert!(arenas_before >= 2, "one arena per retention promotion");
        let bytes_before = machine.old_space.prepared_bytes_used();
        assert!(bytes_before > one_copy);

        let token = machine.quiesce().expect("quiescent");
        let receipt = machine.collect_major(token).expect("major collection");
        assert!(
            receipt.programs.is_empty(),
            "the program is pinned: {receipt:?}"
        );
        assert_eq!(receipt.old_bytes, one_copy);
        assert_eq!(receipt.compacted_bytes, bytes_before - one_copy);
        assert_eq!(machine.old_space.prepared_arenas.len(), 1);
        let arena = machine.old_space.prepared_arenas[0].allocation_range();
        let address = |machine: &PreparedMachine<'_>, handle| {
            tidepool_heap::managed_reference::untag(
                machine.handle_root(handle).expect("live handle").current() as usize,
            )
        };
        assert!(arena.contains(&address(&machine, outer)));
        assert!(arena.contains(&address(&machine, inner)));

        // The field handle still names the outer value's own field object.
        let PreparedOuter::Constructor { fields, .. } = machine
            .inspect_outer(outer, realm)
            .expect("the compacted outer box inspects");
        let [PreparedResult::Managed(field_again)] = fields.as_slice() else {
            panic!("a box has one managed field");
        };
        assert_eq!(
            address(&machine, *field_again),
            address(&machine, inner),
            "sharing survives: one copy, two handles"
        );
        assert!(machine.release(*field_again));
        let observed = machine
            .observe_handle(program, outer, 100)
            .expect("outer observes");
        assert_eq!(boxed_depth(&observed, 930, 931), Some(3), "{observed:?}");
        let observed = machine
            .observe_handle(program, inner, 100)
            .expect("inner observes");
        assert_eq!(boxed_depth(&observed, 930, 931), Some(2), "{observed:?}");

        // Nothing new is garbage: a second collection is a fixed point.
        let token = machine.quiesce().expect("quiescent");
        let receipt = machine
            .collect_major(token)
            .expect("second major collection");
        assert_eq!((receipt.old_bytes, receipt.compacted_bytes), (one_copy, 0));
        assert!(machine.release(outer));
        assert!(machine.release(inner));
        let token = machine.quiesce().expect("quiescent");
        let receipt = machine
            .collect_major(token)
            .expect("third major collection");
        assert_eq!((receipt.old_bytes, receipt.compacted_bytes), (0, one_copy));
        assert!(machine.old_space.prepared_arenas.is_empty());
        assert_eq!(machine.disposition(), MachineDisposition::Reusable);
    }

    /// Slice 1c: a parked frame's continuation -- a heap closure capturing a
    /// constructor -- is moved by compaction (its stowed cell is a
    /// compaction root, its captured environment an edge of the copy), and
    /// the taken continuation is then entered by generated code at its new
    /// address and returns its captured value from the moved environment.
    #[test]
    fn a_parked_continuation_survives_compaction_and_resumes() {
        let (mut machine, program_a) = PreparedMachine::new(
            thunk_to_closure_program(),
            PreparedMachineOptions {
                nursery_bytes: 4096,
            },
        )
        .expect("A installs");
        let program_b = install_linked(
            &mut machine,
            &closure_caller_program(),
            ImportBindings::new(),
        )
        .expect("B installs");
        let realm = RealmId::fresh();
        let call = PreparedCallOptions {
            observation_budget: 0,
            collect_before_observation: false,
        };
        let produced = machine
            .run_entry_retained(program_a, ValueId(0), &[], call, realm)
            .expect("A evaluates its CAF to the closure f");
        let [PreparedResult::Managed(f)] = produced.values.as_slice() else {
            panic!("A's CAF returns one managed closure");
        };
        let f = *f;
        // A released host value is old-space garbage for compaction.
        let garbage = machine
            .managed_builder(|mut builder| {
                let ready = builder.constructor(DataConId(1_301), [])?;
                builder.finish(realm, ready)
            })
            .expect("the Ready value is retained");
        assert!(machine.release(garbage));
        let address = |machine: &PreparedMachine<'_>, handle| {
            tidepool_heap::managed_reference::untag(
                machine.handle_root(handle).expect("live handle").current() as usize,
            )
        };
        let before = address(&machine, f);
        let ranges_before: Vec<_> = machine
            .old_space
            .prepared_arenas
            .iter()
            .map(|arena| arena.allocation_range())
            .collect();
        assert!(
            ranges_before.iter().any(|range| range.contains(&before)),
            "f is a retained heap closure in old space"
        );
        let bytes_before = machine.old_space.prepared_bytes_used();

        let evidence = PreparedFrameEvidence {
            reply: crate::resource_ledger::PreparedReplyEvidence::AtSite {
                owner: program_a,
                row: 0,
            },
            runner: program_b,
            resume_entry: ValueId(0),
            continuation_rep: RuntimeRep::LiftedRef,
        };
        let id = machine
            .park(
                f,
                realm,
                None,
                ParkRequest {
                    principal: PrincipalId::SYSTEM,
                    effect_policy: EffectRunPolicy::SuspendAll,
                    live_payload: LivePayloadPolicy::None,
                    evidence,
                },
            )
            .expect("f parks");

        let token = machine
            .quiesce()
            .expect("parked frames do not block quiescence");
        let receipt = machine.collect_major(token).expect("major collection");
        assert!(
            receipt.programs.is_empty(),
            "the frame keeps A and B: {receipt:?}"
        );
        assert!(
            receipt.compacted_bytes > 0,
            "the released value is reclaimed"
        );
        assert_eq!(receipt.old_bytes, bytes_before - receipt.compacted_bytes);
        assert_eq!(machine.old_space.prepared_arenas.len(), 1);
        let arena = machine.old_space.prepared_arenas[0].allocation_range();
        assert!(ranges_before.iter().all(|range| *range != arena));
        assert_eq!(machine.parked_count(), 1);

        let (taken, taken_evidence) = machine.take_parked(id).expect("the frame is taken");
        assert_eq!(taken_evidence, evidence);
        let moved = address(&machine, taken);
        assert_ne!(moved, before);
        assert!(
            arena.contains(&moved),
            "the continuation lives in the compacted arena"
        );
        let resumed = machine
            .run_entry_retained(
                taken_evidence.runner,
                taken_evidence.resume_entry,
                &[PreparedInput::Managed(taken)],
                call,
                realm,
            )
            .expect("the moved continuation is entered");
        let [PreparedResult::Managed(value)] = resumed.values.as_slice() else {
            panic!("the resumed call retains one managed result");
        };
        assert!(
            arena.contains(&address(&machine, *value)),
            "the captured Ready was read from the moved environment"
        );
        let PreparedOuter::Constructor { identity, .. } = machine
            .inspect_outer(*value, realm)
            .expect("the resumed result inspects");
        assert_eq!(identity, DataConId(1_301));
        assert!(machine.release(*value));
        assert!(machine.release(taken));
        assert_eq!(machine.handle_count(), 0);
        assert_eq!(machine.disposition(), MachineDisposition::Reusable);
    }

    /// Liveness edges (a), (b) and (g): a consumer whose root block imports a
    /// producer's static closure keeps the producer installed while the
    /// consumer is pinned, even after every handle to the producer is
    /// released; unpinning the consumer retires both. A pinned program is
    /// never retired, and the gate refuses a collection while a temporary
    /// root is registered.
    #[test]
    fn parked_frame_evidence_traces_owner_and_runner_import_blocks() {
        let producer_code = Arc::new(s3_closure_producer_program());
        let (mut machine, first_producer) = PreparedMachine::new_shared(
            Arc::clone(&producer_code),
            PreparedMachineOptions {
                nursery_bytes: RunOptions::default().nursery_bytes,
            },
        )
        .unwrap();
        let second_producer = machine
            .install_shared(producer_code, ImportBindings::new())
            .unwrap();
        let call = PreparedCallOptions {
            observation_budget: 100,
            collect_before_observation: false,
        };
        let linked =
            s3_import_consumer_program(s3_closure_producer_identity(), RuntimeRep::LiftedRef, true);
        let consumer_code = Arc::new(machine.compile_for_install(&linked).unwrap());
        let mut consumers = Vec::new();
        for producer in [first_producer, second_producer] {
            let batch = machine
                .run_entry_retained(producer, ValueId(0), &[], call, RealmId::ROOT)
                .unwrap();
            let [PreparedResult::Managed(value)] = batch.values.as_slice() else {
                panic!("producer returns its static closure");
            };
            let mut imports = ImportBindings::new();
            imports.insert(s3_closure_producer_identity(), *value);
            consumers.push(
                machine
                    .install_shared(Arc::clone(&consumer_code), imports)
                    .unwrap(),
            );
            assert!(machine.release(*value));
        }
        let realm = RealmId::fresh();
        let source = machine.retain_top(consumers[0], ValueId(0)).unwrap();
        let continuation = machine.retain_handle_value(source, realm).unwrap();
        assert!(machine.release(source));
        let id = machine
            .park(
                continuation,
                realm,
                None,
                ParkRequest {
                    principal: PrincipalId::SYSTEM,
                    effect_policy: EffectRunPolicy::SuspendAll,
                    live_payload: LivePayloadPolicy::None,
                    evidence: PreparedFrameEvidence {
                        reply: crate::resource_ledger::PreparedReplyEvidence::AtSite {
                            owner: consumers[0],
                            row: 0,
                        },
                        runner: consumers[1],
                        resume_entry: ValueId(0),
                        continuation_rep: RuntimeRep::LiftedRef,
                    },
                },
            )
            .unwrap();
        assert_eq!(machine.handle_count(), 0);

        // The frame's static function carries no captures. Each producer is
        // reachable only through its consumer's installation environment.
        let receipt = machine.collect_major(machine.quiesce().unwrap()).unwrap();
        assert!(
            receipt.programs.is_empty(),
            "live imports retired: {receipt:?}"
        );
        for consumer in consumers {
            let batch = machine
                .run_entry_retained(consumer, ValueId(0), &[], call, realm)
                .expect("both frame programs retain usable imports");
            let [PreparedResult::Managed(value)] = batch.values.as_slice() else {
                panic!("consumer returns its imported closure");
            };
            assert!(machine.release(*value));
        }
        let (continuation, _) = machine.take_parked(id).unwrap();
        assert!(machine.release(continuation));
        let receipt = machine.collect_major(machine.quiesce().unwrap()).unwrap();
        assert_eq!(receipt.programs.len(), 4);
        assert_eq!(machine.residency().programs, 0);
    }

    #[test]
    fn a_static_import_keeps_its_producer_live_until_the_consumer_retires() {
        let (mut machine, program_a) = PreparedMachine::new(
            s3_closure_producer_program(),
            PreparedMachineOptions {
                nursery_bytes: RunOptions::default().nursery_bytes,
            },
        )
        .expect("A installs");
        let call = PreparedCallOptions {
            observation_budget: RunOptions::default().observation_budget,
            collect_before_observation: false,
        };
        let produced = machine
            .run_entry_retained(program_a, ValueId(0), &[], call, RealmId::ROOT)
            .expect("A produces its retained closure f");
        let [PreparedResult::Managed(handle_f)] = produced.values.as_slice() else {
            panic!("A must return one managed closure");
        };
        let mut imports = ImportBindings::new();
        imports.insert(s3_closure_producer_identity(), *handle_f);
        let program_b = install_linked(
            &mut machine,
            &s3_import_consumer_program(
                s3_closure_producer_identity(),
                RuntimeRep::LiftedRef,
                true,
            ),
            imports,
        )
        .expect("B installs against A's closure");
        machine.pin(program_b).expect("B is installed");
        assert!(machine.release(*handle_f));

        // B is pinned; its block imports A's static closure, so A stays.
        let token = machine.quiesce().expect("quiescent");
        let receipt = machine.collect_major(token).expect("major collection");
        assert!(receipt.programs.is_empty(), "nothing retires: {receipt:?}");
        assert_eq!(machine.residency().programs, 2);
        machine
            .run_entry_retained(program_b, ValueId(0), &[], call, RealmId::ROOT)
            .expect("B still reads its import after the collection")
            .values
            .into_iter()
            .for_each(|value| {
                if let PreparedResult::Managed(handle) = value {
                    assert!(machine.release(handle));
                }
            });

        // Unpinned, B is unreachable, and with it A.
        assert!(machine.unpin(program_b));
        let token = machine.quiesce().expect("quiescent");
        let receipt = machine.collect_major(token).expect("major collection");
        assert_eq!(receipt.programs, vec![program_a, program_b]);
        let counts = machine.residency();
        assert_eq!(counts.programs, 0);
        assert_eq!(counts.block_words, 0);
        assert_eq!(counts.persistent_roots, 0);
        assert_eq!(counts.stack_map_links, 0);
        assert_eq!(counts.static_regions, 0);
        assert_eq!((counts.callable_rows, counts.enter_rows), (0, 0));
        assert!(matches!(
            machine.run_entry(program_a, ValueId(0), &[], call, RealmId::ROOT),
            Err(ExecutionError::UnknownProgram(id)) if id == program_a
        ));
        assert_eq!(machine.disposition(), MachineDisposition::Reusable);
    }

    /// Two machines, each installing a program compiled against its own
    /// fresh interner (`CompiledProgram::compile`, never `compile_for_install`
    /// on the other machine), still see identical external wrapper header
    /// words: the boxed-array and byte-array descriptors come from the
    /// process-wide singleton (`ExternalDescriptors::shared`), not from
    /// either machine's own state, so a `Text` or boxed array one machine
    /// builds is readable by generated code on the other.
    #[test]
    fn two_independently_compiled_machines_share_external_header_words() {
        let compiled_a = caf_program(0, false, UpdatePolicy::Memoize);
        let compiled_b = caf_program(0, false, UpdatePolicy::Memoize);
        let headers_a = compiled_a.externals.headers();
        let headers_b = compiled_b.externals.headers();
        assert_eq!(
            headers_a, headers_b,
            "two independently compiled programs must share external wrapper header words"
        );

        let options = PreparedMachineOptions {
            nursery_bytes: RunOptions::default().nursery_bytes,
        };
        let (machine_a, _) = PreparedMachine::new(compiled_a, options).expect("machine A");
        let (machine_b, _) = PreparedMachine::new(compiled_b, options).expect("machine B");

        let cached_a = machine_a
            .interner
            .shared_externals()
            .expect("A cached its externals on install")
            .headers();
        let cached_b = machine_b
            .interner
            .shared_externals()
            .expect("B cached its externals on install")
            .headers();
        assert_eq!(cached_a, headers_a);
        assert_eq!(cached_b, headers_a);
    }

    fn captured_binding(name: &str, generation: u64) -> crate::binding_table::BindingEntry {
        use crate::binding_table::{BindingEntry, BoundValue};
        use tidepool_repr::{BindingName, Generation, SessionModule, SessionVarId};

        BindingEntry {
            name: BindingName(name.into()),
            id: SessionVarId::from_extract(generation),
            module: SessionModule::val(Generation(generation)),
            value: BoundValue {
                handle: PreparedHandle::new(ValueHandle(generation), RuntimeRep::LiftedRef),
                identity: SymbolIdentity {
                    unit: "test".into(),
                    module: format!("Val.G{generation}"),
                    namespace: "value".into(),
                    occurrence: name.into(),
                    record_parent: None,
                },
            },
            type_display: None,
            defining_expr: None,
            scope: crate::scope::ScopeId::ROOT,
        }
    }

    #[test]
    fn second_detached_capture_keeps_shadowed_first_source_binding_alive() {
        use crate::binding_table::BindingTable;
        use crate::scope::ScopeTree;
        use tidepool_repr::{SessionModule, SessionVarId};

        let mut scopes = ScopeTree::new();
        let original = scopes.mint_isolated();
        let mut bindings = BindingTable::new();
        let old = SessionVarId::from_extract(1);
        bindings
            .bind_in(original, captured_binding("value", 1))
            .expect("fresh immutable binding");
        bindings
            .bind_in(original, captured_binding("value", 2))
            .expect("fresh immutable binding");

        let first = scopes.mint_isolated();
        bindings.seed_detached_scope(&scopes, original, first);
        assert_eq!(
            bindings
                .resolve_in(&scopes, first, "value")
                .map(|entry| entry.id),
            Some(SessionVarId::from_extract(2))
        );
        assert_eq!(
            bindings.lease_count(old),
            1,
            "the first capture retains its hidden source dependency"
        );

        let second = scopes.mint_isolated();
        bindings.seed_detached_scope(&scopes, first, second);
        assert_eq!(
            bindings.lease_count(old),
            1,
            "the second capture shares the inherited physical lease"
        );
        for scope in scopes.retire(original) {
            bindings.drain_scope(scope);
        }
        for scope in scopes.retire(first) {
            bindings.drain_scope(scope);
        }
        assert!(
            bindings.get(old).is_some(),
            "the second detached capture still needs this source binding"
        );
        assert!(bindings
            .scope_reachable_modules(&scopes, second)
            .any(|module| module == SessionModule::val(tidepool_repr::Generation(1))));
        for scope in scopes.retire(second) {
            bindings.drain_scope(scope);
        }
        assert!(
            bindings.get(old).is_none(),
            "the final capture released its dependency"
        );
    }

    #[test]
    fn importing_detached_source_retains_its_inherited_hidden_dependency() {
        use crate::binding_table::BindingTable;
        use crate::scope::ScopeTree;
        use tidepool_repr::SessionVarId;

        let mut scopes = ScopeTree::new();
        let original = scopes.mint_isolated();
        let mut bindings = BindingTable::new();
        let old = SessionVarId::from_extract(11);
        bindings
            .bind_in(original, captured_binding("value", 11))
            .expect("fresh immutable binding");
        bindings
            .bind_in(original, captured_binding("value", 12))
            .expect("fresh immutable binding");

        let source = scopes.mint_isolated();
        bindings.seed_detached_scope(&scopes, original, source);
        let receiver = scopes.mint_isolated();
        let receiver_base = scopes.mint_isolated();
        bindings.seed_detached_scope(&scopes, receiver_base, receiver);
        assert!(bindings.retain_scope_dependencies(&scopes, source, receiver));
        assert_eq!(
            bindings.lease_count(old),
            2,
            "the receiver must retain the source's hidden dependency"
        );
        assert!(bindings.retain_scope_dependencies(&scopes, source, receiver));
        assert_eq!(
            bindings.lease_count(old),
            2,
            "repeated import must not acquire a second receiver lease"
        );

        for scope in scopes.retire(original) {
            bindings.drain_scope(scope);
        }
        for scope in scopes.retire(source) {
            bindings.drain_scope(scope);
        }
        assert!(bindings.get(old).is_some());
        for scope in scopes.retire(receiver) {
            bindings.drain_scope(scope);
        }
        assert!(bindings.get(old).is_none());
    }

    #[test]
    fn importing_alias_does_not_double_lease_existing_dependency() {
        use crate::binding_table::BindingTable;
        use crate::scope::ScopeTree;
        use tidepool_repr::SessionVarId;

        let mut scopes = ScopeTree::new();
        let original = scopes.mint_isolated();
        let mut bindings = BindingTable::new();
        let value = SessionVarId::from_extract(21);
        let alias = SessionVarId::from_extract(22);
        bindings
            .bind_in(original, captured_binding("value", 21))
            .expect("fresh immutable binding");

        let receiver = scopes.mint_isolated();
        bindings.seed_detached_scope(&scopes, original, receiver);
        assert_eq!(bindings.lease_count(value), 1);
        let mut alias_entry = captured_binding("alias", 22);
        alias_entry.value.handle = bindings.get(value).unwrap().value.handle;
        bindings
            .bind_alias_in(original, alias_entry, value)
            .expect("same-scope alias");
        let source = scopes.mint_isolated();
        bindings.seed_detached_scope(&scopes, original, source);
        assert_eq!(
            bindings.lease_count(value),
            1,
            "the source capture shares the receiver's existing value lease"
        );
        assert_eq!(bindings.lease_count(alias), 1);

        assert!(bindings.retain_scope_dependencies(&scopes, source, receiver));
        assert_eq!(
            bindings.lease_count(value),
            1,
            "receiver shares the existing value lease through the alias"
        );
        assert_eq!(bindings.lease_count(alias), 2);
        assert!(bindings.retain_scope_dependencies(&scopes, source, receiver));
        assert_eq!(
            bindings.lease_count(value),
            1,
            "repeat import keeps the shared value lease balanced"
        );
        assert_eq!(bindings.lease_count(alias), 2);

        for scope in scopes.retire(original) {
            bindings.drain_scope(scope);
        }
        for scope in scopes.retire(source) {
            bindings.drain_scope(scope);
        }
        assert!(bindings.get(value).is_some());
        for scope in scopes.retire(receiver) {
            bindings.drain_scope(scope);
        }
        assert!(
            bindings.get(value).is_none(),
            "final target release frees the source root"
        );
        assert!(bindings.get(alias).is_none());
    }
}
