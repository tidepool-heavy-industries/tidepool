//! Runtime-owned immutable compilation and private execution admission.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use tidepool_codegen::binding_table::{BindingTipId, SourceLeaseKey};
use tidepool_codegen::scope::ScopeId;
use tidepool_repr::execution_schema::SymbolIdentity;
use tidepool_repr::Generation;
use tidepool_toolchain::checked_cell::{HostBindingInterfaceRequest, PreparedHostTypes};
use tidepool_toolchain::compiler_world::{
    CompletedPrivateCompilerProgress, PrivateCheckedItemProgress, PrivateHostBindingProgress,
    PrivateSettledFrontier,
};

use super::{PersistentSession, PublicVisibilitySnapshot, SessionCompileView, SessionError};

mod scoped_inputs;
pub(super) use scoped_inputs::{AuthorizedRetainedValue, ScopedResolvedInputs};
#[cfg(test)]
mod checked_start_tests;

/// Native execution admission for one originally admitted durable public owner.
/// The attachment owns its lifetime. A surviving shared run store does not
/// keep a dropped or replaced machine attachment ready.
pub struct RuntimeDurablePublicReadiness {
    owner: Arc<RuntimeAdmissionOwner>,
    owner_epoch: u64,
    session: super::SessionId,
    durable: super::RecoveryPublicOwner,
    scope: ScopeId,
    store: std::sync::Weak<super::RunRecoveryStore>,
    attachment: std::sync::Weak<()>,
}

impl RuntimeDurablePublicReadiness {
    /// A run fence blocks execution while a committed placement can remain
    /// current. Currency alone never authorizes executing work.
    pub fn is_current(&self) -> bool {
        self.owner.epoch() == self.owner_epoch
            && self.attachment.upgrade().is_some()
            && self.store.upgrade().is_some()
    }

    pub fn is_ready(&self) -> bool {
        self.owner.epoch() == self.owner_epoch
            && self.attachment.upgrade().is_some()
            && self
                .store
                .upgrade()
                .is_some_and(|store| store.ensure_ready().is_ok())
    }
    pub async fn begin_provider_transition(
        &self,
    ) -> Result<super::ProviderTransition, SessionError> {
        let attachment = self
            .attachment
            .upgrade()
            .ok_or(SessionError::WrongPublicManifestTicket)?;
        let store = self
            .store
            .upgrade()
            .ok_or(SessionError::WrongPublicManifestTicket)?;
        let ticket = store
            .begin_provider_transition()
            .await
            .map_err(|error| SessionError::RecoveryStore(Box::new(error)))?;
        if self.owner.epoch() != self.owner_epoch {
            ticket
                .refuse()
                .await
                .map_err(|error| SessionError::RecoveryStore(Box::new(error)))?;
            return Err(SessionError::WrongPublicManifestTicket);
        }
        Ok(ticket.retain_attachment(attachment, store))
    }

    pub async fn check_ready_async(&self) -> Result<(), SessionError> {
        let _attachment = self
            .attachment
            .upgrade()
            .ok_or(SessionError::WrongPublicManifestTicket)?;
        let store = self
            .store
            .upgrade()
            .ok_or(SessionError::WrongPublicManifestTicket)?;
        store
            .ensure_ready_async()
            .await
            .map_err(|error| SessionError::RecoveryStore(Box::new(error)))?;
        if self.owner.epoch() != self.owner_epoch {
            return Err(SessionError::WrongPublicManifestTicket);
        }
        Ok(())
    }

    pub fn session(&self) -> super::SessionId {
        self.session
    }
    pub fn scope(&self) -> ScopeId {
        self.scope
    }
    pub fn durable_owner(&self) -> &super::RecoveryPublicOwner {
        &self.durable
    }
}

#[derive(Debug, thiserror::Error)]
pub enum HostCarrierAdmissionFailure {
    #[error("host carrier differs from its single original binder recipe: items={items}, first={first:?}, binders={binders}")]
    Shape {
        items: usize,
        first: Option<tidepool_toolchain::cell_plan::ParsedCellPlanKind>,
        binders: usize,
    },
    #[error("parser item index differs at {position}: observed={observed}")]
    ItemOrder { position: usize, observed: usize },
}

/// Read-only diagnostics of private work discarded by generation replacement.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiscardedPrivateBinding {
    pub id: tidepool_repr::SessionVarId,
    pub name: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SupersededCompilerProgress {
    Unchanged,
    Checked,
    TerminalPrefix,
    HostChanged,
    /// An admitted program ended before its complete private frontier was sealed.
    Incomplete,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiscardedPrivateWrites {
    pub bindings: Vec<DiscardedPrivateBinding>,
    pub declarations: bool,
    pub accepted_host_mounts: u64,
    pub compiler_progress: SupersededCompilerProgress,
}

/// Both outcomes retire only the original private scope and publish no names.
/// Counts describe the actual synchronous scope retirement, not freed bytes;
/// surviving external leases keep their independently owned values alive.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SupersededPrivateExecution {
    Empty {
        retirement: super::ScopeRetirement,
    },
    Discarded {
        writes: DiscardedPrivateWrites,
        retirement: super::ScopeRetirement,
    },
}

/// A detached lexical owner captured in the same checkout as its public base.
/// Its scope retains exact binding and native shares through the existing
/// binding-store owner; completion must retire that scope once.
pub struct PrivateExecutionAdmission {
    pub(super) library: uuid::Uuid,
    session: super::SessionId,
    pub(super) owner: Arc<RuntimeAdmissionOwner>,
    pub(super) owner_epoch: u64,
    pub(super) durable_owner: Option<super::RecoveryPublicOwner>,
    pub(super) scope_lease: Arc<RuntimeLexicalScopeLease>,
    public_scope: ScopeId,
    private_scope: ScopeId,
    compiler_basis: PrivateExecutionCompilerBasis,
    binding_tip: BindingTipId,
    pub(super) completed_values: parking_lot::Mutex<
        std::collections::HashMap<tidepool_repr::SessionVarId, CertifiedPrivateValueWrite>,
    >,
    state: Arc<parking_lot::Mutex<PrivateExecutionState>>,
    final_intent: parking_lot::Mutex<Option<Arc<super::FrozenWorldExecution>>>,
}

/// One notebook's terminal native obligation. This retains the original
/// admission and publication arbitration, never an actor or cleanup callback.
/// The caller retains it until the enclosing checkout has settled.
#[must_use]
pub struct PrivateExecutionCleanup {
    admission: Arc<PrivateExecutionAdmission>,
    decision: Arc<super::PublicationDecision>,
}

/// A checkout-local observation; Ready does not acknowledge outer checkout
/// restoration or release custody held by another owner.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrivateExecutionCleanupProgress {
    PublicationPending,
    CheckedWorkPending,
    HostMountsPending(usize),
    Ready,
}

impl PrivateExecutionCleanup {
    pub fn admission(&self) -> &Arc<PrivateExecutionAdmission> {
        &self.admission
    }

    pub fn owner_stamp(&self) -> super::OwnerStamp {
        self.admission.owner_stamp()
    }

    pub(super) fn begin_cleanup(&self) -> Result<PrivateExecutionCleanupProgress, SessionError> {
        if matches!(
            self.decision.terminal_cleanup_phase(),
            super::PublicationPhase::CommitClaimed { .. }
        ) {
            return Ok(PrivateExecutionCleanupProgress::PublicationPending);
        }
        let mut state = self.admission.state.lock();
        if state.phase == PrivateExecutionPhase::Freezing {
            return Err(SessionError::StaleStagedDeclaration);
        }
        if state.phase != PrivateExecutionPhase::Closed {
            state.phase = PrivateExecutionPhase::Closing;
        }
        Ok(PrivateExecutionCleanupProgress::Ready)
    }
}

static_assertions::assert_not_impl_any!(PrivateExecutionCleanup: Clone, Copy);

struct PrivateExecutionState {
    phase: PrivateExecutionPhase,
    authored: PrivateAuthoredProgram,
    accepted_visible_revision: u64,
    applied_visible_revision: u64,
    unapplied_visible_hosts: std::collections::HashSet<tidepool_repr::SessionVarId>,
    accepted_host_progress: Option<Arc<PrivateHostBindingProgress>>,
    pending_hosts: std::collections::HashMap<tidepool_repr::SessionVarId, HostInputVisibility>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PrivateExecutionPhase {
    Open,
    Freezing,
    Frozen,
    Superseded,
    Closing,
    Closed,
}

impl PrivateExecutionState {
    /// Prepare the next ordered cursor before any item publishes its writes.
    /// Only the final item can turn the running cell into a settled frontier.
    fn after_item(
        &self,
        prefix: &Arc<RuntimeCheckedPrefix>,
        next: usize,
        successor: &tidepool_toolchain::compiler_world::CheckedWorldSuccessor,
    ) -> Result<PrivateAuthoredProgram, SessionError> {
        let digest = prefix.admission.digest();
        let settled = PrivateExecutionAdmission::active_terminal(self, digest)?;
        if next == prefix.program.items().len() {
            Ok(PrivateAuthoredProgram::Ready(
                settled.complete_program(&prefix.program, successor)?,
            ))
        } else {
            Ok(PrivateAuthoredProgram::Active {
                prefix: Arc::downgrade(prefix),
                admission_digest: digest,
                settled: Arc::clone(settled),
                predecessor: Arc::clone(successor.world()),
            })
        }
    }
}

enum PrivateAuthoredProgram {
    Ready(Arc<PrivateSettledFrontier>),
    Active {
        prefix: std::sync::Weak<RuntimeCheckedPrefix>,
        admission_digest: [u8; 32],
        settled: Arc<PrivateSettledFrontier>,
        predecessor: Arc<tidepool_toolchain::compiler_world::CompilerWorld>,
    },
    Failed,
    ReturnedAfterRetirement {
        completion: ReturnedProgramCompletion,
        bindings: Vec<DiscardedPrivateBinding>,
    },
    Superseded(PrivateCheckedItemProgress),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ReturnedProgramCompletion {
    Complete,
    UnrunTrailingItems,
}

/// A freeze borrows its exact completed private owner. Compiler evidence alone
/// cannot construct this runtime frontier or substitute a different admission.
pub(super) struct CompletedPrivateFrontier<'a> {
    admission: &'a PrivateExecutionAdmission,
    frontier: Arc<PrivateSettledFrontier>,
    scope_lease: Arc<RuntimeLexicalScopeLease>,
}

impl<'a> CompletedPrivateFrontier<'a> {
    pub(super) fn admission(&self) -> &'a PrivateExecutionAdmission {
        self.admission
    }

    pub(super) fn publication(&self) -> CompletedPrivateCompilerProgress {
        self.frontier.publication()
    }

    pub(super) fn scope_lease(&self) -> &Arc<RuntimeLexicalScopeLease> {
        &self.scope_lease
    }
}

static_assertions::assert_not_impl_any!(CompletedPrivateFrontier<'static>: Clone, Copy);

impl std::fmt::Debug for PrivateAuthoredProgram {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Ready(frontier) => formatter.debug_tuple("Ready").field(frontier).finish(),
            Self::Active {
                admission_digest,
                predecessor,
                ..
            } => formatter
                .debug_struct("Active")
                .field("admission_digest", admission_digest)
                .field("predecessor", predecessor.logical_id())
                .finish(),
            Self::Failed => formatter.write_str("Failed"),
            Self::ReturnedAfterRetirement {
                completion,
                bindings,
            } => formatter
                .debug_struct("ReturnedAfterRetirement")
                .field("completion", completion)
                .field("bindings", bindings)
                .finish(),
            Self::Superseded(progress) => {
                formatter.debug_tuple("Superseded").field(progress).finish()
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostInputVisibility {
    /// Only the request's qualified preamble imports this input by name.
    Hidden,
    /// Available in the ordinary unqualified notebook namespace.
    Visible,
}

#[derive(Clone, Copy, Debug)]
enum PrivateHostDeltaDisposition {
    Applied,
    Superseded,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ScopeSourceRetirement {
    RetireSourceAdmission,
    PreserveHeldSourceAdmission,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum PrivateHostMountWindow {
    OpenExecution,
    FreezingForPublication,
}

impl PrivateHostMountWindow {
    fn admits(self, phase: PrivateExecutionPhase) -> bool {
        phase == PrivateExecutionPhase::Open
            || self == Self::FreezingForPublication && phase == PrivateExecutionPhase::Freezing
    }
}

pub(super) struct PrivateFreezeTransition<'a> {
    admission: &'a PrivateExecutionAdmission,
    committed: bool,
}

impl PrivateFreezeTransition<'_> {
    pub(super) fn commit(mut self) {
        self.admission.state.lock().phase = PrivateExecutionPhase::Frozen;
        self.committed = true;
    }
}

impl Drop for PrivateFreezeTransition<'_> {
    fn drop(&mut self) {
        if !self.committed {
            let mut state = self.admission.state.lock();
            if state.phase == PrivateExecutionPhase::Freezing {
                state.phase = PrivateExecutionPhase::Open;
            }
        }
    }
}

/// Finite work custody is separate from the facts retained after installation.
#[derive(Debug)]
pub struct ResidentSessionWork<T> {
    facts: Arc<T>,
    residency: super::ResidentSessionResidency,
}
impl<T> ResidentSessionWork<T> {
    fn new(facts: T, residency: super::ResidentSessionResidency) -> Self {
        Self {
            facts: Arc::new(facts),
            residency,
        }
    }
    pub fn facts(&self) -> &Arc<T> {
        &self.facts
    }
    pub fn residency(&self) -> &super::ResidentSessionResidency {
        &self.residency
    }
}
impl<T> Clone for ResidentSessionWork<T> {
    fn clone(&self) -> Self {
        Self {
            facts: self.facts.clone(),
            residency: self.residency.clone(),
        }
    }
}
impl<T> std::ops::Deref for ResidentSessionWork<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.facts
    }
}
pub type PrivatePreparationWork = ResidentSessionWork<PrivatePreparationSnapshot>;
pub type CellAdmissionWork = ResidentSessionWork<RuntimeCellAdmission>;

/// One exact authored preparation offer. It names the session's current World
/// association and accepted/applied watermarks without owning mutable state.
pub struct PrivatePreparationSnapshot {
    execution: Arc<PrivateExecutionAdmission>,
    association: Arc<super::inspection::InspectionWorldAssociation>,
    accepted_revision: u64,
    applied_revision: u64,
    frontier: Arc<PrivateSettledFrontier>,
    selected_input: Option<tidepool_repr::SessionVarId>,
}

/// A parser receives the exact readiness snapshot and its hidden input together.
/// A private cell without a hidden input still needs its execution's source.
pub struct PrivateCellPreparation {
    snapshot: PrivatePreparationWork,
    operand: Option<Arc<RuntimeWorldCellOperand>>,
}

impl PrivateCellPreparation {
    pub(super) fn issue(
        session: &PersistentSession,
        snapshot: PrivatePreparationWork,
        selected: Option<(&PendingHostValueWrite, super::resident::BindingLease)>,
    ) -> Result<Self, SessionError> {
        if snapshot.selected_input != selected.as_ref().map(|(input, _)| input.id) {
            return Err(SessionError::StaleStagedDeclaration);
        }
        let operand = selected
            .map(|(input, binding)| input.world_cell_operand(session, &snapshot, binding))
            .transpose()?;
        snapshot.ensure_current()?;
        Ok(Self { snapshot, operand })
    }

    pub fn snapshot(&self) -> &PrivatePreparationWork {
        &self.snapshot
    }

    pub fn world(&self) -> &Arc<tidepool_toolchain::compiler_world::CompilerWorld> {
        self.snapshot.world()
    }

    pub fn has_input(&self) -> bool {
        self.operand.is_some()
    }

    pub(super) fn admit_parser(
        &self,
        source: &super::RuntimeSourceCompilerTransaction,
    ) -> Result<
        Option<Arc<tidepool_toolchain::compiler_world::CompilerWorldCellOperand>>,
        SessionError,
    > {
        // Preparation can wait for a compiler lease while its input retires.
        // Reservation rechecks changes that race the actual parser request.
        self.snapshot.ensure_current()?;
        let execution = self.snapshot.execution();
        let expected = execution.original_source()?;
        source.admit_original(&expected, Some(execution.retained_lexical_scope()))?;
        Ok(self
            .operand
            .as_ref()
            .map(|operand| Arc::clone(&operand.compiler)))
    }
}

/// A checked carrier borrows the exact original and target that issued its
/// World. Only the resident session can combine these with work custody.
pub struct HostCellPreparation {
    target: HostCellTarget,
    custody: super::inspection::InspectionWorldCustody,
}

enum HostCellTarget {
    Published(Arc<super::inspection::InspectionWorldAssociation>),
    Private(Arc<PrivateHostCarrierPreparation>),
}

impl HostCellTarget {
    fn association(&self) -> &Arc<super::inspection::InspectionWorldAssociation> {
        match self {
            Self::Published(association) => association,
            Self::Private(preparation) => &preparation.association,
        }
    }
}

impl HostCellPreparation {
    pub(super) fn residency(&self) -> &super::ResidentSessionResidency {
        &self.custody.residency
    }

    pub(super) fn admit_parser(
        &self,
        source: &super::RuntimeSourceCompilerTransaction,
    ) -> Result<&Arc<tidepool_toolchain::compiler_world::CompilerWorld>, SessionError> {
        source.admit_original(
            &self.custody.original_source,
            Some(self.custody.target.clone()),
        )?;
        Ok(&self.target.association().world)
    }
}

/// An idle carrier reconciles accepted host deltas before capture; an active
/// program retains its exact parked predecessor.
pub struct PrivateHostCarrierPreparation {
    execution: Arc<PrivateExecutionAdmission>,
    association: Arc<super::inspection::InspectionWorldAssociation>,
    constructor: PrivateHostConstructor,
    mode: PrivateCarrierMode,
}

/// A checked constructor has no reusable interface. A fresh interface keeps
/// the exact runtime constructor that supplied its compiler projection.
enum PrivateHostConstructor {
    Checked {
        authority_digest: [u8; 32],
    },
    Retained {
        prototype: Arc<super::resident::HostBindingPrototype>,
        types: PreparedHostTypes,
    },
}

enum PrivateCarrierMode {
    Ready(Arc<PrivateSettledFrontier>),
    Active { admission_digest: [u8; 32] },
}

impl PrivateHostCarrierPreparation {
    pub fn world(&self) -> &Arc<tidepool_toolchain::compiler_world::CompilerWorld> {
        match &self.constructor {
            PrivateHostConstructor::Checked { .. } => &self.association.world,
            PrivateHostConstructor::Retained { types, .. } => types.world(),
        }
    }

    pub(super) fn scope(&self) -> ScopeId {
        self.execution.private_scope()
    }
}

impl PrivatePreparationSnapshot {
    pub(super) fn ensure_current(&self) -> Result<(), SessionError> {
        execution_snapshot_is_ready(&self.execution.state.lock(), self)
    }

    pub(super) fn execution(&self) -> &Arc<PrivateExecutionAdmission> {
        &self.execution
    }

    pub fn world(&self) -> &Arc<tidepool_toolchain::compiler_world::CompilerWorld> {
        &self.association.world
    }

    pub(super) fn association(&self) -> &Arc<super::inspection::InspectionWorldAssociation> {
        &self.association
    }
}

struct PrivateExecutionCompilerBasis {
    published: Arc<super::inspection::InspectionWorldAssociation>,
    private_key: super::persistent::CompileViewKey,
    source: Arc<super::GenerationArtifactReference>,
    original_source: Arc<RuntimeOriginalSource>,
    public_target: Arc<RuntimeLexicalScopeLease>,
    admitted: PublicVisibilitySnapshot,
    admitted_context: Option<Arc<tidepool_toolchain::declaration_join::ExactDeclarationContext>>,
}

fn private_pending_is_ready(
    state: &PrivateExecutionState,
    selected: Option<tidepool_repr::SessionVarId>,
) -> bool {
    match selected {
        Some(id) => {
            state.pending_hosts.len() == 1
                && state.pending_hosts.get(&id) == Some(&HostInputVisibility::Hidden)
        }
        None => state.pending_hosts.is_empty(),
    }
}

fn execution_snapshot_is_ready(
    state: &PrivateExecutionState,
    snapshot: &PrivatePreparationSnapshot,
) -> Result<(), SessionError> {
    if state.phase != PrivateExecutionPhase::Open
        || state.accepted_visible_revision != snapshot.accepted_revision
        || state.applied_visible_revision != snapshot.applied_revision
        || snapshot.accepted_revision != snapshot.applied_revision
        || !private_pending_is_ready(state, snapshot.selected_input)
        || !matches!(&state.authored, PrivateAuthoredProgram::Ready(frontier)
            if Arc::ptr_eq(frontier, &snapshot.frontier))
    {
        return Err(SessionError::StaleStagedDeclaration);
    }
    Ok(())
}

/// Exact facts captured when a private execution borrows a published World.
/// Cloning them preserves the SAME admitted association and source Arcs; none
/// of these facts reconstruct a compiler view or issue execution authority.
pub(super) struct WorldExecutionAdmissionFacts {
    pub(super) published: Arc<super::inspection::InspectionWorldAssociation>,
    pub(super) source: Arc<super::GenerationArtifactReference>,
    pub(super) original_source: Arc<RuntimeOriginalSource>,
    pub(super) public_target: Arc<RuntimeLexicalScopeLease>,
    pub(super) admitted: PublicVisibilitySnapshot,
    pub(super) admitted_context:
        Option<Arc<tidepool_toolchain::declaration_join::ExactDeclarationContext>>,
}

#[derive(Clone)]
pub(super) struct CertifiedPrivateValueWrite {
    name: String,
    identity: SymbolIdentity,
    generation: Generation,
    root_id: u64,
    pub(super) proof: CertifiedPrivateValueProof,
    visible_host: Option<PrivateVisibleHostPublication>,
}

#[derive(Clone)]
pub(super) enum CertifiedPrivateValueProof {
    Execution(Arc<tidepool_toolchain::checked_cell::ExactCompiledItem>),
    HostInterface(Arc<tidepool_toolchain::checked_cell::ExactHostBindingInterface>),
}

impl CertifiedPrivateValueProof {
    fn generation(&self) -> Result<u64, SessionError> {
        match self {
            Self::Execution(proof) => proof.value_generation().map_err(SessionError::from),
            Self::HostInterface(proof) => Ok(proof.generation()),
        }
    }
    fn same_original(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Execution(a), Self::Execution(b)) => Arc::ptr_eq(a, b),
            (Self::HostInterface(a), Self::HostInterface(b)) => Arc::ptr_eq(a, b),
            _ => false,
        }
    }
}

enum BindingInterfaceTarget {
    Direct(ScopeId),
    PrivateHost(Arc<PrivateHostCarrierPreparation>),
    Activation {
        snapshot: Arc<PrivatePreparationSnapshot>,
        predecessor: ActivationBindingPredecessor,
    },
}

impl BindingInterfaceTarget {
    fn scope(&self) -> ScopeId {
        match self {
            Self::Direct(scope) => *scope,
            Self::PrivateHost(preparation) => preparation.scope(),
            Self::Activation { snapshot, .. } => snapshot.execution().private_scope(),
        }
    }
}

enum ActivationBindingPredecessor {
    Fresh,
    ReplaceInherited {
        id: tidepool_repr::SessionVarId,
        scope: ScopeId,
        module: tidepool_repr::SessionModule,
        identity: SymbolIdentity,
        root_id: u64,
    },
}

/// One thin-interface slot with its issued native binding target.
/// Issuance cannot consume this reservation or publish a binding.
pub(super) struct RuntimeBindingInterfaceReservation {
    owner: Arc<RuntimeAdmissionOwner>,
    owner_epoch: u64,
    pub(super) session_root: PathBuf,
    visibility: PublicVisibilitySnapshot,
    view_digest: [u8; 32],
    pub(super) request: Arc<HostBindingInterfaceRequest>,
    consumed: std::sync::atomic::AtomicBool,
    target: BindingInterfaceTarget,
}

impl RuntimeBindingInterfaceReservation {
    pub(super) fn scope(&self) -> ScopeId {
        self.target.scope()
    }

    pub(super) fn activation_snapshot(&self) -> Option<&Arc<PrivatePreparationSnapshot>> {
        match &self.target {
            BindingInterfaceTarget::Activation { snapshot, .. } => Some(snapshot),
            BindingInterfaceTarget::Direct(_) | BindingInterfaceTarget::PrivateHost(_) => None,
        }
    }
}

/// The exclusive checkout has spent the reservation. Installing a native host
/// constructor can register source owners and advance visibility. Check the
/// term placement at binding time without reusing the pre-install World key.
pub(super) struct ConsumedBindingInterface<'a>(&'a RuntimeBindingInterfaceReservation);

impl<'a> ConsumedBindingInterface<'a> {
    pub(super) fn reserved(&self) -> &'a RuntimeBindingInterfaceReservation {
        self.0
    }

    pub(super) fn validate_placement(
        &self,
        session: &PersistentSession,
    ) -> Result<(), SessionError> {
        session.validate_binding_placement(self.0.request.binding(), &self.0.target)
    }
}

/// The host builder's executable owner remains independent of the fresh
/// interface's receiving compiler environment.
pub struct RuntimeHostBindingAdmission {
    pub(super) reservation: Arc<RuntimeBindingInterfaceReservation>,
    pub(super) prototype: Arc<super::resident::HostBindingPrototype>,
}

impl RuntimeHostBindingAdmission {
    pub fn interface_request(&self) -> &Arc<HostBindingInterfaceRequest> {
        &self.reservation.request
    }
}

impl PersistentSession {
    pub(super) fn validate_fresh_host_binding_in(
        &self,
        scope: ScopeId,
        binding: &str,
    ) -> Result<(), SessionError> {
        if !self.scope_tree().is_live(scope) {
            return Err(SessionError::DeadScope(scope));
        }
        if self.resolve_in(scope, binding).is_some()
            || self.has_lib()
                && self
                    .lib()
                    .current_declarations_in(scope)
                    .iter()
                    .any(|(item, _)| item.value_names().any(|name| name == binding))
        {
            return Err(SessionError::HostBindingNameCollision {
                scope,
                binding: binding.to_owned(),
            });
        }
        Ok(())
    }

    pub(super) fn admit_binding_interface(
        &mut self,
        scope: ScopeId,
        binding: String,
        prototype: Arc<tidepool_toolchain::checked_cell::ExactHostBindingPrototype>,
        authority_digest: [u8; 32],
    ) -> Result<Arc<RuntimeBindingInterfaceReservation>, SessionError> {
        if self
            .source_lease_in(scope)?
            .private_lifecycle
            .get()
            .is_some()
        {
            return Err(SessionError::WorldCellRequiresServicePreparation);
        }
        self.admit_binding_interface_target(
            binding,
            prototype,
            authority_digest,
            BindingInterfaceTarget::Direct(scope),
        )
    }

    pub(super) fn admit_activation_binding_interface(
        &mut self,
        snapshot: &Arc<PrivatePreparationSnapshot>,
        prototype: Arc<tidepool_toolchain::checked_cell::ExactHostBindingPrototype>,
        authority_digest: [u8; 32],
    ) -> Result<Arc<RuntimeBindingInterfaceReservation>, SessionError> {
        let execution = snapshot.execution();
        snapshot.ensure_current()?;
        let binding = super::resident::RuntimeActivationInput::binding_name().to_owned();
        let predecessor = match self.resolve_in(execution.private_scope(), &binding) {
            None => ActivationBindingPredecessor::Fresh,
            Some(entry)
                if entry.scope != execution.private_scope()
                    && execution
                        .admitted_public()?
                        .bindings
                        .iter()
                        .any(|(name, id)| name == &binding && *id == entry.id) =>
            {
                ActivationBindingPredecessor::ReplaceInherited {
                    id: entry.id,
                    scope: entry.scope,
                    module: entry.module,
                    identity: entry.value.identity.clone(),
                    root_id: entry.value.handle.raw().0,
                }
            }
            Some(_) => {
                return Err(SessionError::HostBindingNameCollision {
                    scope: execution.private_scope(),
                    binding,
                })
            }
        };
        self.admit_binding_interface_target(
            binding,
            prototype,
            authority_digest,
            BindingInterfaceTarget::Activation {
                snapshot: snapshot.clone(),
                predecessor,
            },
        )
    }

    fn admit_binding_interface_target(
        &mut self,
        binding: String,
        prototype: Arc<tidepool_toolchain::checked_cell::ExactHostBindingPrototype>,
        authority_digest: [u8; 32],
        target: BindingInterfaceTarget,
    ) -> Result<Arc<RuntimeBindingInterfaceReservation>, SessionError> {
        let scope = target.scope();
        if !self.scope_tree().is_live(scope) {
            return Err(SessionError::DeadScope(scope));
        }
        self.admit_source_work_in(scope)?;
        self.validate_binding_target(&binding, &target)?;
        let visibility = self
            .public_visibility_snapshot_in(scope)
            .ok_or(SessionError::StaleStagedDeclaration)?;
        let view = self
            .scoped_compile_view_in(scope)
            .ok_or(SessionError::StaleStagedDeclaration)?;
        let view_digest = view.digest();
        let owner_epoch = self.admission_owner().epoch();
        let mut digest = blake3::Hasher::new();
        digest.update(b"TidepoolRuntimeBindingInterface3");
        digest.update(self.admission_owner().identity.as_bytes());
        digest.update(&owner_epoch.to_le_bytes());
        digest.update(&scope.0.to_le_bytes());
        digest.update(&view_digest);
        digest.update(&(binding.len() as u64).to_le_bytes());
        digest.update(binding.as_bytes());
        digest.update(&prototype.digest());
        digest.update(&authority_digest);
        let prepared = match &target {
            BindingInterfaceTarget::Direct(_) => {
                digest.update(b"direct");
                prototype.prepare_in_declarations(view.projection().exact_context.as_deref())?
            }
            BindingInterfaceTarget::PrivateHost(preparation) => {
                digest.update(b"private-host");
                digest.update(preparation.world().logical_id());
                let PrivateHostConstructor::Retained { types, .. } = &preparation.constructor
                else {
                    return Err(SessionError::StaleStagedDeclaration);
                };
                types
                    .get(&prototype)
                    .ok_or(SessionError::StaleStagedDeclaration)?
                    .clone()
            }
            BindingInterfaceTarget::Activation { snapshot, .. } => {
                digest.update(b"activation");
                digest.update(snapshot.world().logical_id());
                snapshot.world().prepare_activation_type(&prototype)?
            }
        };
        let (generation, _) = self.reserve_value_generations(1)?;
        digest.update(&generation.0.to_le_bytes());
        let request =
            prepared.interface_request(*digest.finalize().as_bytes(), generation, binding)?;
        Ok(Arc::new(RuntimeBindingInterfaceReservation {
            owner: self.admission_owner().clone(),
            owner_epoch,
            session_root: view.projection().root.clone(),
            visibility,
            view_digest,
            request,
            consumed: std::sync::atomic::AtomicBool::new(false),
            target,
        }))
    }

    pub(super) fn admit_host_binding_interface(
        &mut self,
        scope: ScopeId,
        binding: String,
        prototype: Arc<super::resident::HostBindingPrototype>,
    ) -> Result<Arc<RuntimeHostBindingAdmission>, SessionError> {
        let reservation = self.admit_binding_interface(
            scope,
            binding,
            prototype.compiler().clone(),
            prototype.authority_digest(),
        )?;
        Ok(Arc::new(RuntimeHostBindingAdmission {
            reservation,
            prototype,
        }))
    }

    pub(super) fn admit_private_host_binding_interface(
        &mut self,
        preparation: Arc<PrivateHostCarrierPreparation>,
        binding: String,
    ) -> Result<Arc<RuntimeHostBindingAdmission>, SessionError> {
        let PrivateHostConstructor::Retained { prototype, .. } = &preparation.constructor else {
            return Err(SessionError::StaleStagedDeclaration);
        };
        let prototype = prototype.clone();
        let reservation = self.admit_binding_interface_target(
            binding,
            prototype.compiler().clone(),
            prototype.authority_digest(),
            BindingInterfaceTarget::PrivateHost(preparation),
        )?;
        Ok(Arc::new(RuntimeHostBindingAdmission {
            reservation,
            prototype,
        }))
    }

    fn validate_binding_target(
        &self,
        binding: &str,
        target: &BindingInterfaceTarget,
    ) -> Result<(), SessionError> {
        if let BindingInterfaceTarget::PrivateHost(preparation) = target {
            self.validate_private_host_carrier(preparation)?;
        }
        self.validate_binding_placement(binding, target)
    }

    fn validate_binding_placement(
        &self,
        binding: &str,
        target: &BindingInterfaceTarget,
    ) -> Result<(), SessionError> {
        let scope = target.scope();
        let (snapshot, predecessor) = match target {
            BindingInterfaceTarget::Direct(_) | BindingInterfaceTarget::PrivateHost(_) => {
                return self.validate_fresh_host_binding_in(scope, binding);
            }
            BindingInterfaceTarget::Activation {
                snapshot,
                predecessor,
            } => (snapshot, predecessor),
        };
        let execution = snapshot.execution();
        execution.ensure_open()?;
        if binding != super::resident::RuntimeActivationInput::binding_name()
            || !Arc::ptr_eq(&execution.owner, self.admission_owner())
            || execution.owner_epoch != self.admission_owner().epoch()
            || self
                .lib()
                .current_declarations_in(scope)
                .iter()
                .any(|(item, _)| item.value_names().any(|name| name == binding))
        {
            return Err(SessionError::StaleStagedDeclaration);
        }
        if !Arc::ptr_eq(
            &self.current_private_world_association(execution)?,
            snapshot.association(),
        ) {
            return Err(SessionError::StaleStagedDeclaration);
        }
        let current = self.resolve_in(scope, binding);
        let valid = match (predecessor, current) {
            (ActivationBindingPredecessor::Fresh, None) => true,
            (
                ActivationBindingPredecessor::ReplaceInherited {
                    id,
                    scope: expected_scope,
                    module,
                    identity,
                    root_id,
                },
                Some(entry),
            ) => {
                entry.id == *id
                    && entry.scope == *expected_scope
                    && entry.scope != scope
                    && entry.module == *module
                    && entry.value.identity == *identity
                    && entry.value.handle.raw().0 == *root_id
            }
            _ => false,
        };
        if valid {
            Ok(())
        } else {
            Err(SessionError::StaleStagedDeclaration)
        }
    }

    pub(super) fn validate_binding_interface(
        &self,
        admission: &RuntimeBindingInterfaceReservation,
        interface: &tidepool_toolchain::checked_cell::ExactHostBindingInterface,
    ) -> Result<(), SessionError> {
        if !Arc::ptr_eq(&admission.owner, self.admission_owner())
            || admission.owner_epoch != self.admission_owner().epoch()
            || !interface.issued_for(&admission.request)
            || self
                .public_visibility_snapshot_in(admission.scope())
                .as_ref()
                != Some(&admission.visibility)
            || self.compile_view_digest_in(admission.scope()) != Some(admission.view_digest)
            || admission
                .consumed
                .load(std::sync::atomic::Ordering::Acquire)
        {
            return Err(SessionError::StaleStagedDeclaration);
        }
        self.validate_binding_target(admission.request.binding(), &admission.target)
    }

    pub(super) fn consume_binding_interface<'a>(
        &self,
        admission: &'a RuntimeBindingInterfaceReservation,
        interface: &tidepool_toolchain::checked_cell::ExactHostBindingInterface,
    ) -> Result<ConsumedBindingInterface<'a>, SessionError> {
        self.validate_binding_interface(admission, interface)?;
        admission
            .consumed
            .compare_exchange(
                false,
                true,
                std::sync::atomic::Ordering::AcqRel,
                std::sync::atomic::Ordering::Acquire,
            )
            .map_err(|_| SessionError::StaleStagedDeclaration)?;
        Ok(ConsumedBindingInterface(admission))
    }
}
impl CertifiedPrivateValueWrite {
    pub(super) fn name(&self) -> &str {
        &self.name
    }

    pub(super) fn visible_host(&self) -> Option<&PrivateVisibleHostPublication> {
        self.visible_host.as_ref()
    }

    pub(super) fn matches(&self, entry: &tidepool_codegen::binding_table::BindingEntry) -> bool {
        entry.module == tidepool_repr::SessionModule::val(self.generation)
            && entry.value.identity == self.identity
            && entry.value.handle.raw().0 == self.root_id
            && entry.name.0 == self.name
    }
}

/// An original checked host mount awaiting acceptance by its effect owner.
/// This proves a native write, not completion of the surrounding Haskell item.
/// Dropping it does not accept publication; the caller retains the mount's
/// ordinary abandonment guard until accepting this receipt.
pub struct PendingHostValueWrite {
    binder: super::BoundBinder,
    owner: Arc<RuntimeAdmissionOwner>,
    owner_epoch: u64,
    scope: ScopeId,
    id: tidepool_repr::SessionVarId,
    write: CertifiedPrivateValueWrite,
    private_mount: Option<PrivateHostMount>,
}

/// Until the native mount succeeds, dropping this registration abandons
/// only the pending host slot. The mounted write then owns settlement.
pub(super) struct PendingActivationMount(Option<PreparedActivationMountWrite>);

impl PendingActivationMount {
    pub(super) fn mounted(mut self) -> PreparedActivationMountWrite {
        self.0.take().expect("one private activation registration")
    }
}

impl Drop for PendingActivationMount {
    fn drop(&mut self) {
        if let Some(write) = self.0.take() {
            let binding = write.binder.var_id;
            if let Err(error) = write.abandon() {
                tracing::error!(target: "tidepool::session::private_host_mount",
                    ?binding, %error, "unmounted activation lost its pending host slot");
            }
        }
    }
}

/// Prevalidated activation receipt recipe retained across the native mount.
/// Only a committed mount supplies its actual root and successor association.
pub(super) struct PreparedActivationMountWrite {
    owner: Arc<RuntimeAdmissionOwner>,
    owner_epoch: u64,
    execution: Arc<PrivateExecutionAdmission>,
    binder: super::BoundBinder,
    interface: Arc<tidepool_toolchain::checked_cell::ExactHostBindingInterface>,
    before: Arc<super::inspection::InspectionWorldAssociation>,
}

impl PreparedActivationMountWrite {
    pub(super) fn before(&self) -> &Arc<super::inspection::InspectionWorldAssociation> {
        &self.before
    }

    pub(super) fn abandon(self) -> Result<(), SessionError> {
        self.execution.settle_pending_host(
            tidepool_repr::SessionVarId::from_extract(self.binder.var_id),
            HostInputVisibility::Visible,
        )
    }

    pub(super) fn committed(
        self,
        root_id: u64,
        after: Arc<super::inspection::InspectionWorldAssociation>,
    ) -> PendingHostValueWrite {
        PendingHostValueWrite {
            binder: self.binder.clone(),
            owner: self.owner,
            owner_epoch: self.owner_epoch,
            scope: self.execution.private_scope(),
            id: tidepool_repr::SessionVarId::from_extract(self.binder.var_id),
            write: CertifiedPrivateValueWrite {
                name: self.binder.name.clone(),
                identity: SymbolIdentity {
                    unit: "main".into(),
                    module: self.binder.module,
                    namespace: "value".into(),
                    occurrence: self.binder.name,
                    record_parent: None,
                },
                generation: self.interface.value_interface_certificate().owner().gen,
                root_id,
                proof: CertifiedPrivateValueProof::HostInterface(self.interface),
                visible_host: None,
            },
            private_mount: Some(PrivateHostMount {
                execution: self.execution,
                before: self.before,
                after,
                kind: HostInputVisibility::Visible,
            }),
        }
    }
}

/// The actual runtime owner's transition across one fresh private input.
struct PrivateHostMount {
    execution: Arc<PrivateExecutionAdmission>,
    before: Arc<super::inspection::InspectionWorldAssociation>,
    after: Arc<super::inspection::InspectionWorldAssociation>,
    kind: HostInputVisibility,
}

#[derive(Clone)]
pub(super) struct PrivateVisibleHostPublication {
    pub(super) before: Arc<super::inspection::InspectionWorldAssociation>,
    pub(super) after: Arc<super::inspection::InspectionWorldAssociation>,
}

/// One actual private host input, paired with its compiler interface and roots.
/// This never adds the input to the public compiler World.
struct RuntimeWorldCellOperand {
    compiler: Arc<tidepool_toolchain::compiler_world::CompilerWorldCellOperand>,
    write: CertifiedPrivateValueWrite,
    _binding: super::resident::BindingLease,
}

impl RuntimeWorldCellOperand {
    fn matches(
        &self,
        input: &PendingHostValueWrite,
        compiler: &Arc<tidepool_toolchain::compiler_world::CompilerWorldCellOperand>,
    ) -> bool {
        Arc::ptr_eq(&self.compiler, compiler)
            && self.compiler.session_var() == input.id
            && self.write.name == input.write.name
            && self.write.identity == input.write.identity
            && self.write.generation == input.write.generation
            && self.write.root_id == input.write.root_id
            && self.write.proof.same_original(&input.write.proof)
    }
}

impl std::fmt::Debug for PendingHostValueWrite {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PendingHostValueWrite")
            .field("scope", &self.scope)
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

impl PendingHostValueWrite {
    pub(super) fn private_mount_owner(
        &self,
    ) -> Option<(&Arc<PrivateExecutionAdmission>, &super::BoundBinder)> {
        self.private_mount
            .as_ref()
            .map(|mount| (&mount.execution, &self.binder))
    }

    pub(super) fn accept_original_mount(&mut self) -> Result<(), SessionError> {
        let execution = self
            .private_mount
            .as_ref()
            .ok_or(SessionError::StaleStagedDeclaration)?
            .execution
            .clone();
        self.accept(&execution)
    }

    /// Actual scope retirement releases binding ownership even while a compiled
    /// consumer still leases its root. It does not require the source to reopen.
    pub(super) fn settle_retired_scope(
        &self,
        session: &PersistentSession,
        execution: &PrivateExecutionAdmission,
    ) -> Result<(), SessionError> {
        let mount = self
            .private_mount
            .as_ref()
            .filter(|mount| std::ptr::eq(mount.execution.as_ref(), execution))
            .ok_or(SessionError::StaleStagedDeclaration)?;
        if !Arc::ptr_eq(&self.owner, session.admission_owner())
            || !Arc::ptr_eq(&self.owner, &execution.owner)
            || self.owner_epoch != execution.owner_epoch
            || self.scope != execution.private_scope()
            || session.scope_tree().is_live(self.scope)
            || session
                .bindings()
                .get(self.id)
                .is_some_and(|entry| entry.scope != self.scope || !self.write.matches(entry))
        {
            return Err(SessionError::StaleStagedDeclaration);
        }
        execution.settle_pending_host(self.id, mount.kind)
    }

    pub(super) fn prepare_activation_mount(
        session: &PersistentSession,
        snapshot: &PrivatePreparationSnapshot,
        binder: &super::BoundBinder,
        interface: Arc<tidepool_toolchain::checked_cell::ExactHostBindingInterface>,
    ) -> Result<PendingActivationMount, SessionError> {
        let execution = snapshot.execution();
        let before = snapshot.association();
        let certified =
            super::turn::decode_bound_binder(interface.binder()).map_err(SessionError::Compile)?;
        if !Arc::ptr_eq(&execution.owner, session.admission_owner())
            || execution.owner_epoch != session.admission_owner().epoch()
            || session
                .lib()
                .tips
                .get(&execution.private_scope())
                .and_then(|tip| tip.inspection_world.live())
                .is_none_or(|live| !Arc::ptr_eq(live, before))
            || certified.name != binder.name
            || certified.var_id != binder.var_id
            || certified.module != binder.module
        {
            return Err(SessionError::StaleStagedDeclaration);
        }
        let write = PreparedActivationMountWrite {
            owner: session.admission_owner().clone(),
            owner_epoch: session.admission_owner().epoch(),
            execution: execution.clone(),
            binder: binder.clone(),
            interface,
            before: before.clone(),
        };
        execution.register_pending_host(
            tidepool_repr::SessionVarId::from_extract(binder.var_id),
            HostInputVisibility::Visible,
        )?;
        Ok(PendingActivationMount(Some(write)))
    }

    pub(super) fn id(&self) -> tidepool_repr::SessionVarId {
        self.id
    }

    fn world_cell_operand(
        &self,
        session: &PersistentSession,
        snapshot: &PrivatePreparationSnapshot,
        binding: super::resident::BindingLease,
    ) -> Result<Arc<RuntimeWorldCellOperand>, SessionError> {
        self.private_hidden_mount_key(session, snapshot.execution())?;
        if !binding.retained_bindings().contains(&self.id) {
            return Err(SessionError::StaleStagedDeclaration);
        }
        let world = snapshot.world();
        use tidepool_toolchain::compiler_world::{
            CompilerWorldCellOperand, WorldCellOperandExposure,
        };
        let compiler = match &self.write.proof {
            CertifiedPrivateValueProof::Execution(proof) => {
                CompilerWorldCellOperand::from_checked_host_execution(
                    world,
                    WorldCellOperandExposure::Input,
                    self.scope.0,
                    proof,
                )?
            }
            CertifiedPrivateValueProof::HostInterface(proof) => {
                CompilerWorldCellOperand::from_host_interface(
                    world,
                    WorldCellOperandExposure::Input,
                    self.scope.0,
                    proof,
                )?
            }
        };
        if compiler.session_var() != self.id
            || compiler.symbol() != &self.write.identity
            || compiler.generation() != self.write.generation.0
            || compiler.defining_scope() != self.scope.0
        {
            return Err(SessionError::StaleStagedDeclaration);
        }
        Ok(Arc::new(RuntimeWorldCellOperand {
            compiler,
            write: self.write.clone(),
            _binding: binding,
        }))
    }

    pub(super) fn mounted(
        session: &PersistentSession,
        scope: ScopeId,
        binder: &super::BoundBinder,
        execution: Arc<tidepool_toolchain::checked_cell::ExactCompiledItem>,
    ) -> Result<Self, SessionError> {
        Self::mounted_with_proof(
            session,
            scope,
            binder,
            CertifiedPrivateValueProof::Execution(execution),
        )
    }

    pub(super) fn mounted_host_interface(
        session: &PersistentSession,
        scope: ScopeId,
        binder: &super::BoundBinder,
        interface: Arc<tidepool_toolchain::checked_cell::ExactHostBindingInterface>,
    ) -> Result<Self, SessionError> {
        Self::mounted_with_proof(
            session,
            scope,
            binder,
            CertifiedPrivateValueProof::HostInterface(interface),
        )
    }

    fn mounted_with_proof(
        session: &PersistentSession,
        scope: ScopeId,
        binder: &super::BoundBinder,
        proof: CertifiedPrivateValueProof,
    ) -> Result<Self, SessionError> {
        let generation = proof.generation()?;
        let id = tidepool_repr::SessionVarId::from_extract(binder.var_id);
        let entry = session
            .resolve_in(scope, &binder.name)
            .filter(|entry| {
                entry.id == id && entry.scope == scope && entry.module.gen.0 == generation
            })
            .ok_or(SessionError::StaleStagedDeclaration)?;
        Ok(Self {
            binder: binder.clone(),
            owner: session.admission_owner().clone(),
            owner_epoch: session.admission_owner().epoch(),
            scope,
            id,
            write: CertifiedPrivateValueWrite {
                name: entry.name.0.clone(),
                identity: entry.value.identity.clone(),
                generation: entry.module.gen,
                root_id: entry.value.handle.raw().0,
                proof,
                visible_host: None,
            },
            private_mount: None,
        })
    }

    pub(super) fn retain_private_hidden_mount(
        mut self,
        session: &PersistentSession,
        execution: Arc<PrivateExecutionAdmission>,
        before: Arc<super::inspection::InspectionWorldAssociation>,
        after: Arc<super::inspection::InspectionWorldAssociation>,
    ) -> Result<Self, SessionError> {
        if !self.matches_private_mount(session, &execution)
            || !Arc::ptr_eq(&before.world, &after.world)
            || !Arc::ptr_eq(&before.base.source, &after.base.source)
            || !before
                .base
                .original_source
                .same_observation(&after.base.original_source)
            || !before.base.target.same_observation(&after.base.target)
            || !session.inspection_world_base_is_current(
                &after.base,
                &after.base.source,
                &execution.original_source()?,
            )
            || !session
                .lib()
                .tips
                .get(&self.scope)
                .and_then(|tip| tip.inspection_world.live())
                .is_some_and(|live| Arc::ptr_eq(live, &after))
        {
            return Err(SessionError::StaleStagedDeclaration);
        }
        self.private_mount = Some(PrivateHostMount {
            execution,
            before,
            after,
            kind: HostInputVisibility::Hidden,
        });
        Ok(self)
    }

    pub(super) fn retain_private_visible_mount(
        mut self,
        session: &PersistentSession,
        execution: Arc<PrivateExecutionAdmission>,
        before: Arc<super::inspection::InspectionWorldAssociation>,
        after: Arc<super::inspection::InspectionWorldAssociation>,
    ) -> Result<Self, SessionError> {
        if !self.matches_private_mount(session, &execution)
            || !Arc::ptr_eq(&before.world, &after.world)
            || !Arc::ptr_eq(&before.base.source, &after.base.source)
            || !before
                .base
                .original_source
                .same_observation(&after.base.original_source)
            || !before.base.target.same_observation(&after.base.target)
            || !session.inspection_world_base_is_current(
                &after.base,
                &after.base.source,
                &execution.original_source()?,
            )
            || !session
                .lib()
                .tips
                .get(&self.scope)
                .and_then(|tip| tip.inspection_world.live())
                .is_some_and(|live| Arc::ptr_eq(live, &after))
        {
            return Err(SessionError::StaleStagedDeclaration);
        }
        self.private_mount = Some(PrivateHostMount {
            execution,
            before,
            after,
            kind: HostInputVisibility::Visible,
        });
        Ok(self)
    }

    pub(super) fn matches_private_mount(
        &self,
        session: &PersistentSession,
        execution: &PrivateExecutionAdmission,
    ) -> bool {
        Arc::ptr_eq(&self.owner, &execution.owner)
            && Arc::ptr_eq(&self.owner, session.admission_owner())
            && self.owner_epoch == execution.owner_epoch
            && self.owner_epoch == self.owner.epoch()
            && self.scope == execution.private_scope()
            && session
                .bindings()
                .get(self.id)
                .is_some_and(|entry| entry.scope == self.scope && self.write.matches(entry))
            && self
                .private_mount
                .as_ref()
                .is_none_or(|mount| std::ptr::eq(mount.execution.as_ref(), execution))
    }

    pub(super) fn private_mount_visibility(
        &self,
        session: &PersistentSession,
        execution: &PrivateExecutionAdmission,
        id: tidepool_repr::SessionVarId,
    ) -> Result<HostInputVisibility, SessionError> {
        if self.id != id || !self.matches_private_mount(session, execution) {
            return Err(SessionError::StaleStagedDeclaration);
        }
        self.private_mount
            .as_ref()
            .map(|mount| mount.kind)
            .ok_or(SessionError::StaleStagedDeclaration)
    }

    pub(super) fn private_hidden_mount_key(
        &self,
        session: &PersistentSession,
        execution: &Arc<PrivateExecutionAdmission>,
    ) -> Result<super::persistent::CompileViewKey, SessionError> {
        let mount = self
            .private_mount
            .as_ref()
            .filter(|mount| mount.kind == HostInputVisibility::Hidden)
            .ok_or(SessionError::StaleStagedDeclaration)?;
        let original_source = execution.original_source()?;
        if !Arc::ptr_eq(&mount.execution, execution)
            || !self.matches_private_mount(session, execution)
            || !session
                .lib()
                .tips
                .get(&self.scope)
                .and_then(|tip| tip.inspection_world.live())
                .is_some_and(|live| {
                    Arc::ptr_eq(&live.base.owner, session.admission_owner())
                        && live.base.epoch == session.admission_owner().epoch()
                        && live.base.source.sha256() == mount.after.base.source.sha256()
                        && live.base.original_source.matches(&original_source)
                        && live.base.target.matches(&execution.scope_lease)
                })
        {
            return Err(SessionError::StaleStagedDeclaration);
        }
        session
            .compile_view_key_in(self.scope)
            .ok_or(SessionError::StaleStagedDeclaration)
    }

    pub(super) fn has_private_visible_mount(&self) -> bool {
        self.private_mount
            .as_ref()
            .is_some_and(|mount| mount.kind == HostInputVisibility::Visible)
    }

    /// Transfer an accepted effect's exact write to its existing private owner.
    /// Final publication revalidates the native identity under machine checkout.
    pub fn accept(&mut self, admission: &PrivateExecutionAdmission) -> Result<(), SessionError> {
        let mount = self
            .private_mount
            .as_ref()
            .filter(|mount| mount.kind == HostInputVisibility::Visible)
            .ok_or(SessionError::StaleStagedDeclaration)?;
        if !Arc::ptr_eq(&self.owner, &admission.owner)
            || self.owner_epoch != admission.owner_epoch
            || self.owner_epoch != self.owner.epoch()
            || self.scope != admission.private_scope
            || !std::ptr::eq(mount.execution.as_ref(), admission)
        {
            return Err(SessionError::StaleStagedDeclaration);
        }

        let mut state = admission.state.lock();
        if state.phase != PrivateExecutionPhase::Open
            || state.pending_hosts.get(&self.id) != Some(&HostInputVisibility::Visible)
            || admission.frozen_intent().is_some()
        {
            return Err(SessionError::StaleStagedDeclaration);
        }
        let accepted_revision = state
            .accepted_visible_revision
            .checked_add(1)
            .ok_or(SessionError::StaleStagedDeclaration)?;
        let mut completed = admission.completed_values.lock();
        if let Some(prior) = completed.get(&self.id) {
            if prior.name != self.write.name
                || prior.identity != self.write.identity
                || prior.generation != self.write.generation
                || prior.root_id != self.write.root_id
                || !prior.proof.same_original(&self.write.proof)
                || prior.visible_host.as_ref().is_none_or(|prior| {
                    !Arc::ptr_eq(&prior.before, &mount.before)
                        || !Arc::ptr_eq(&prior.after, &mount.after)
                })
            {
                return Err(SessionError::StaleStagedDeclaration);
            }
        } else {
            let mut write = self.write.clone();
            write.visible_host = Some(PrivateVisibleHostPublication {
                before: mount.before.clone(),
                after: mount.after.clone(),
            });
            completed.insert(self.id, write);
            state.unapplied_visible_hosts.insert(self.id);
            state.accepted_visible_revision = accepted_revision;
        }
        state.pending_hosts.remove(&self.id);
        drop(completed);
        drop(state);
        self.private_mount.take();
        Ok(())
    }
}

impl PrivateExecutionAdmission {
    /// Consume the newly issued admission before any shared alias escapes.
    pub(super) fn into_cleanup(
        self,
        decision: Arc<super::PublicationDecision>,
    ) -> PrivateExecutionCleanup {
        PrivateExecutionCleanup {
            admission: Arc::new(self),
            decision,
        }
    }

    pub(super) fn frozen_intent(&self) -> Option<Arc<super::FrozenWorldExecution>> {
        self.final_intent.lock().clone()
    }

    pub(super) fn retain_frozen_intent(&self, intent: Arc<super::FrozenWorldExecution>) {
        let mut retained = self.final_intent.lock();
        assert!(
            retained.is_none(),
            "one frozen intent per private execution"
        );
        *retained = Some(intent);
    }

    pub(super) fn finish_cleanup(&self) -> Result<PrivateExecutionCleanupProgress, SessionError> {
        // Existing completion takes prefix exclusion before private exclusion.
        let prefix = match &self.state.lock().authored {
            PrivateAuthoredProgram::Active { prefix, .. } => prefix.upgrade(),
            _ => None,
        };
        let mut prefix_state = prefix.as_ref().map(|prefix| prefix.state.lock());
        let mut state = self.state.lock();
        if !matches!(
            state.phase,
            PrivateExecutionPhase::Closing | PrivateExecutionPhase::Closed
        ) {
            return Err(SessionError::StaleStagedDeclaration);
        }
        if prefix_state
            .as_ref()
            .is_some_and(|state| state.running().is_some())
        {
            return Ok(PrivateExecutionCleanupProgress::CheckedWorkPending);
        }
        if !state.pending_hosts.is_empty() {
            return Ok(PrivateExecutionCleanupProgress::HostMountsPending(
                state.pending_hosts.len(),
            ));
        }
        if matches!(state.authored, PrivateAuthoredProgram::Active { .. }) {
            if let Some(prefix) = prefix_state.as_mut() {
                prefix.phase = CellPhase::Failed(prefix.snapshot().clone());
            }
            state.authored = PrivateAuthoredProgram::Failed;
        }
        state.phase = PrivateExecutionPhase::Closed;
        let intent = self.final_intent.lock().take();
        drop(state);
        drop(prefix_state);
        // Publication retries preserve the same Arc until terminal close.
        // External publication owners retain their own exact selection.
        drop(intent);
        Ok(PrivateExecutionCleanupProgress::Ready)
    }

    pub(super) fn admit_pending_host_retirement(&self) -> Result<(), SessionError> {
        if matches!(
            self.state.lock().phase,
            PrivateExecutionPhase::Open | PrivateExecutionPhase::Closing
        ) {
            Ok(())
        } else {
            Err(SessionError::StaleStagedDeclaration)
        }
    }

    /// Exact admission incarnation, retained independently of source liveness.
    pub fn owner_stamp(&self) -> super::OwnerStamp {
        super::OwnerStamp {
            owner: self.owner.clone(),
            epoch: self.owner_epoch,
        }
    }

    pub fn checked_progress(&self) -> PrivateCheckedItemProgress {
        match &self.state.lock().authored {
            PrivateAuthoredProgram::Ready(frontier) => match frontier.publication() {
                CompletedPrivateCompilerProgress::Checked(_) => {
                    PrivateCheckedItemProgress::Completed
                }
                CompletedPrivateCompilerProgress::TerminalPrefix(_) => {
                    PrivateCheckedItemProgress::TerminalPrefix
                }
                _ => PrivateCheckedItemProgress::NotStarted,
            },
            PrivateAuthoredProgram::Active { .. }
            | PrivateAuthoredProgram::Failed
            | PrivateAuthoredProgram::ReturnedAfterRetirement { .. } => {
                PrivateCheckedItemProgress::Started
            }
            PrivateAuthoredProgram::Superseded(progress) => *progress,
        }
    }

    pub(super) fn completed_frontier(
        &self,
        world: &Arc<tidepool_toolchain::compiler_world::CompilerWorld>,
    ) -> Result<CompletedPrivateFrontier<'_>, SessionError> {
        let state = self.state.lock();
        if !matches!(
            state.phase,
            PrivateExecutionPhase::Freezing | PrivateExecutionPhase::Frozen
        ) {
            return Err(super::SessionTransitionReason::WrongPhase.into());
        }
        match &state.authored {
            PrivateAuthoredProgram::Ready(frontier)
                if frontier.matches_world(world)
                    && state.accepted_visible_revision == state.applied_visible_revision
                    && state.pending_hosts.is_empty() =>
            {
                Ok(CompletedPrivateFrontier {
                    admission: self,
                    frontier: Arc::clone(frontier),
                    scope_lease: Arc::clone(&self.scope_lease),
                })
            }
            _ => Err(SessionError::WorldCellPublicationIncomplete),
        }
    }

    pub(super) fn begin_freeze(&self) -> Result<Option<PrivateFreezeTransition<'_>>, SessionError> {
        let mut state = self.state.lock();
        match state.phase {
            PrivateExecutionPhase::Frozen => {
                return self
                    .frozen_intent()
                    .map(|_| None)
                    .ok_or(SessionError::StaleStagedDeclaration);
            }
            PrivateExecutionPhase::Freezing
            | PrivateExecutionPhase::Superseded
            | PrivateExecutionPhase::Closing
            | PrivateExecutionPhase::Closed => {
                return Err(SessionError::StaleStagedDeclaration);
            }
            PrivateExecutionPhase::Open => {}
        }
        if !state.pending_hosts.is_empty()
            || !matches!(state.authored, PrivateAuthoredProgram::Ready(_))
        {
            tracing::debug!(target: "tidepool::session::private_host_mount",
                scope = self.private_scope.0, phase = ?state.phase, progress = ?state.authored,
                pending_hosts = state.pending_hosts.len(),
                accepted_revision = state.accepted_visible_revision,
                applied_revision = state.applied_visible_revision,
                "private freeze refused before reconciliation");
            return Err(SessionError::WorldCellPublicationIncomplete);
        }
        state.phase = PrivateExecutionPhase::Freezing;
        Ok(Some(PrivateFreezeTransition {
            admission: self,
            committed: false,
        }))
    }

    pub(super) fn ensure_open(&self) -> Result<(), SessionError> {
        let state = self.state.lock();
        if state.phase != PrivateExecutionPhase::Open {
            tracing::debug!(
                target: "tidepool::session::private_host_mount",
                progress = ?state.authored,
                phase = ?state.phase,
                "private execution open check refused after freeze"
            );
            Err(SessionError::StaleStagedDeclaration)
        } else {
            Ok(())
        }
    }

    pub(super) fn register_pending_host(
        &self,
        id: tidepool_repr::SessionVarId,
        kind: HostInputVisibility,
    ) -> Result<(), SessionError> {
        let mut state = self.state.lock();
        if state.phase != PrivateExecutionPhase::Open || state.pending_hosts.contains_key(&id) {
            return Err(SessionError::StaleStagedDeclaration);
        }
        state.pending_hosts.insert(id, kind);
        Ok(())
    }

    pub(super) fn settle_pending_host(
        &self,
        id: tidepool_repr::SessionVarId,
        kind: HostInputVisibility,
    ) -> Result<(), SessionError> {
        let mut state = self.state.lock();
        if state.pending_hosts.get(&id) == Some(&kind) {
            state.pending_hosts.remove(&id);
            Ok(())
        } else {
            Err(SessionError::StaleStagedDeclaration)
        }
    }

    /// Commit one exact private retirement while excluding freeze and
    /// acceptance for the whole transition. The binding, World association
    /// and pending-host ownership become observable together.
    pub(super) fn commit_pending_retirement(
        &self,
        id: tidepool_repr::SessionVarId,
        kind: HostInputVisibility,
        commit: impl FnOnce() -> Result<(), SessionError>,
    ) -> Result<(), SessionError> {
        let mut state = self.state.lock();
        if !matches!(
            state.phase,
            PrivateExecutionPhase::Open | PrivateExecutionPhase::Closing
        ) || state.pending_hosts.get(&id) != Some(&kind)
        {
            return Err(SessionError::StaleStagedDeclaration);
        }
        commit()?;
        state.pending_hosts.remove(&id);
        Ok(())
    }

    fn claim_authored_program(
        &self,
        prefix: &Arc<RuntimeCheckedPrefix>,
        snapshot: &PrivatePreparationSnapshot,
        state: &mut PrivateExecutionState,
    ) -> Result<(), SessionError> {
        let admission_digest = prefix.admission.digest();
        if state.phase != PrivateExecutionPhase::Open {
            return Err(SessionError::StaleStagedDeclaration);
        }
        if matches!(&state.authored, PrivateAuthoredProgram::Active { admission_digest: active, .. }
            if *active == admission_digest)
        {
            return Ok(());
        }
        execution_snapshot_is_ready(state, snapshot)?;
        state.authored = PrivateAuthoredProgram::Active {
            prefix: Arc::downgrade(prefix),
            admission_digest,
            settled: snapshot.frontier.clone(),
            predecessor: snapshot.world().clone(),
        };
        Ok(())
    }

    fn active_terminal(
        state: &PrivateExecutionState,
        admission_digest: [u8; 32],
    ) -> Result<&Arc<PrivateSettledFrontier>, SessionError> {
        match &state.authored {
            PrivateAuthoredProgram::Active {
                admission_digest: active,
                settled,
                ..
            } if state.phase == PrivateExecutionPhase::Open && *active == admission_digest => {
                Ok(settled)
            }
            _ => Err(SessionError::StaleStagedDeclaration),
        }
    }

    fn fail_authored_program(&self, admission_digest: [u8; 32]) {
        let mut state = self.state.lock();
        if matches!(&state.authored,
            PrivateAuthoredProgram::Active { admission_digest: active, .. }
                if *active == admission_digest)
        {
            state.authored = PrivateAuthoredProgram::Failed;
        }
    }

    pub(super) fn accepted_host_progress(&self) -> Option<Arc<PrivateHostBindingProgress>> {
        self.state.lock().accepted_host_progress.clone()
    }

    pub fn pending_host_count(&self) -> usize {
        self.state.lock().pending_hosts.len()
    }

    pub(super) fn current_visible_watermarks(&self) -> (u64, u64) {
        let state = self.state.lock();
        (
            state.accepted_visible_revision,
            state.applied_visible_revision,
        )
    }

    /// Share the exact admitted scope without minting a different selection.
    pub fn retained_lexical_scope(&self) -> Arc<RuntimeLexicalScopeLease> {
        self.scope_lease.clone()
    }

    /// The semantic public base captured when this execution began. A World
    /// execution keeps the admitted visibility snapshot even though checking
    /// consumes the issued world key and binding tip instead of a rebuilt view.
    pub fn admitted_public(&self) -> Result<&PublicVisibilitySnapshot, SessionError> {
        Ok(&self.compiler_basis.admitted)
    }
    pub fn public_scope(&self) -> ScopeId {
        self.public_scope
    }
    pub fn private_scope(&self) -> ScopeId {
        self.private_scope
    }
    pub fn session(&self) -> super::SessionId {
        self.session
    }
    pub fn view(&self) -> Result<&SessionCompileView, SessionError> {
        Err(SessionError::WorldCellRequiresServicePreparation)
    }
    pub(super) fn world_basis(
        &self,
    ) -> Result<
        (
            &Arc<tidepool_toolchain::compiler_world::CompilerWorld>,
            &super::persistent::CompileViewKey,
        ),
        SessionError,
    > {
        Ok((
            &self.compiler_basis.published.world,
            &self.compiler_basis.private_key,
        ))
    }

    // boundary: see CELL-PREPARATION-BOUNDARY.md
    /// The held compiler world this execution borrowed. Planning uses it to
    /// parse authored source; holding it confers no checked output authority.
    pub fn compiler_world(
        &self,
    ) -> Result<&Arc<tidepool_toolchain::compiler_world::CompilerWorld>, SessionError> {
        self.world_basis().map(|(world, _)| world)
    }

    // boundary: see CELL-PREPARATION-BOUNDARY.md
    /// Original source A captured with the published world. The private
    /// placement's lease is target B and stays separately reachable through
    /// [`Self::retained_lexical_scope`].
    pub fn original_source(&self) -> Result<Arc<RuntimeOriginalSource>, SessionError> {
        Ok(self.compiler_basis.original_source.clone())
    }

    /// The exact published association and actual source/public target custody
    /// captured by this execution's sole World birth owner.
    pub(super) fn world_execution_facts(&self) -> WorldExecutionAdmissionFacts {
        let basis = &self.compiler_basis;
        WorldExecutionAdmissionFacts {
            published: basis.published.clone(),
            source: basis.source.clone(),
            original_source: basis.original_source.clone(),
            public_target: basis.public_target.clone(),
            admitted: basis.admitted.clone(),
            admitted_context: basis.admitted_context.clone(),
        }
    }

    pub fn binding_tip(&self) -> BindingTipId {
        self.binding_tip
    }
    pub fn durable_owner(&self) -> Option<&super::RecoveryPublicOwner> {
        self.durable_owner.as_ref()
    }
}

/// One runtime-owned cell admission retaining its held World reservation.
/// Source leases and execution
/// purpose remain runtime authority; parser receipts supply expectations only.
/// Original declaration and value identities are burned before preparation.
pub struct RuntimeCellAdmission {
    owner: Arc<RuntimeAdmissionOwner>,
    owner_epoch: u64,
    session: super::SessionId,
    purpose: RuntimeCellPurpose,
    _retained_scope: Arc<RuntimeLexicalScopeLease>,
    prefix_started: std::sync::atomic::AtomicBool,
    scope: ScopeId,
    reserved_generations: Vec<Generation>,
    initial_value_generation: Generation,
    compiler_basis: RuntimeWorldCellInputs,
    declarations: RuntimeCellDeclarations,
    digest: tidepool_toolchain::checked_cell::AdmissionDigest,
}

struct RuntimeCellDeclarations {
    root: PathBuf,
    basis: Option<super::lexical_projection::CapturedDeclarationBasis>,
    prepared_declarations: std::sync::OnceLock<
        Vec<(
            tidepool_toolchain::checked_cell::ExactCheckedItem,
            Arc<super::lexical_projection::PreparedAuthoredDeclaration>,
        )>,
    >,
}

struct RuntimeWorldCellInputs {
    reservation: Arc<tidepool_toolchain::cell_plan::CompilerWorldCellReservation>,
    preparation: Option<Arc<PrivatePreparationSnapshot>>,
    association: Arc<super::inspection::InspectionWorldAssociation>,
    source: Arc<super::GenerationArtifactReference>,
    /// Original A is independent of the separately captured receiving target B.
    original_source: Arc<RuntimeOriginalSource>,
    historical_native_sources: super::resident::HistoricalNativeSources,
    // The operand's binding custody outlives source and private preparation release.
    _operand: Option<Arc<RuntimeWorldCellOperand>>,
}

/// The purpose retained by an actual World cell reservation.
enum RuntimeCellPurpose {
    PrivateExecution(Arc<PrivateExecutionAdmission>),
    HostCarrier {
        binding: String,
        expected: super::resident::HostBindingType,
        authority_digest: [u8; 32],
        private_preparation: Option<Arc<PrivateHostCarrierPreparation>>,
    },
}

/// A prototype can outlive its cache entry. Keep source custody and identify
/// the issuing machine independently of the original source and lexical target.
pub(super) struct RuntimeHostPrototypeReceipt {
    pub(super) authority_digest: [u8; 32],
    issuer: std::sync::Weak<RuntimeAdmissionOwner>,
    epoch: u64,
    session: super::SessionId,
    _original_source: Arc<RuntimeOriginalSource>,
    _reservation: Arc<tidepool_toolchain::cell_plan::CompilerWorldCellReservation>,
}

impl RuntimeHostPrototypeReceipt {
    pub(super) fn belongs_to(&self, session: &PersistentSession) -> bool {
        self.issuer
            .ptr_eq(&Arc::downgrade(session.admission_owner()))
            && self.epoch == session.admission_owner().epoch()
            && session.has_lib()
            && self.session == session.lib().session_id()
    }
}

impl RuntimeCellPurpose {
    fn frame_authorization(&self, frame: &mut impl FnMut(&[u8])) {
        match self {
            Self::PrivateExecution(_) => frame(b"TidepoolPrivateExecutionAdmission1"),
            Self::HostCarrier {
                binding,
                expected,
                authority_digest,
                ..
            } => {
                frame(b"TidepoolHostCarrierAdmission2");
                frame(authority_digest);
                frame(binding.as_bytes());
                expected.frame_authorization(frame);
            }
        }
    }
}

/// An admission lifetime exists before the lazy machine bootstrap and is
/// distinct from recoverable source-session IDs and per-store counters.
pub(super) struct RuntimeAdmissionOwner {
    identity: uuid::Uuid,
    epoch: std::sync::atomic::AtomicU64,
    source_issuance: parking_lot::RwLock<()>,
    retired: parking_lot::Mutex<Vec<RuntimeAdmissionRelease>>,
    lexical_leases: parking_lot::Mutex<BTreeMap<ScopeId, RuntimeLexicalScopeRecord>>,
    session_live: std::sync::atomic::AtomicBool,
    uncertain_scopes: std::sync::Weak<parking_lot::Mutex<RuntimeUnconfirmedSourceCustody>>,
}

struct RuntimeLexicalScopeRecord {
    owner_epoch: u64,
    lexical_live: bool,
    lease: Option<std::sync::Weak<RuntimeLexicalScopeLease>>,
    original_source: Option<std::sync::Weak<RuntimeOriginalSource>>,
    owns_source_admission: bool,
    source_admission: super::RuntimeSourceAdmission,
    // The actual canonical lease owns strong prerequisites. Keeping them
    // strong in the issuer's own record would form owner→lease→owner cycles.
    prerequisites: Vec<std::sync::Weak<RuntimeLexicalScopeLease>>,
    source_prerequisites: Vec<std::sync::Weak<RuntimeOriginalSource>>,
}

#[derive(Default)]
pub(super) struct RuntimeUnconfirmedSourceCustody {
    pub(super) originals: Vec<Arc<RuntimeOriginalSource>>,
    pub(super) targets: Vec<Arc<RuntimeLexicalScopeLease>>,
}

enum RuntimeAdmissionRelease {
    Lexical { scope: ScopeId, owner_epoch: u64 },
    OriginalSource { scope: ScopeId, owner_epoch: u64 },
}

/// Canonical original-source authority, independent of mutable lexical roots.
/// Its scope is a diagnostic identity and does not assert lexical liveness.
pub struct RuntimeOriginalSource {
    owner: Arc<RuntimeAdmissionOwner>,
    owner_epoch: u64,
    scope: ScopeId,
    source_admission: super::RuntimeSourceAdmission,
    prerequisites: Vec<Arc<RuntimeOriginalSource>>,
}

impl RuntimeOriginalSource {
    fn validate_local_source_issuer(&self) -> Result<(), super::SourceAdmissionError> {
        let canonical = self
            .owner
            .session_live
            .load(std::sync::atomic::Ordering::Acquire)
            && self.owner_epoch == self.owner.epoch()
            && self
                .owner
                .lexical_leases
                .lock()
                .get(&self.scope)
                .is_some_and(|record| {
                    record.owner_epoch == self.owner_epoch
                        && record.source_admission.same_owner(&self.source_admission)
                        && record
                            .original_source
                            .as_ref()
                            .and_then(std::sync::Weak::upgrade)
                            .is_some_and(|source| std::ptr::eq(source.as_ref(), self))
                });
        if canonical {
            Ok(())
        } else {
            Err(super::SourceAdmissionError::StaleSourceLease)
        }
    }

    pub fn validate_source_issuer(self: &Arc<Self>) -> Result<(), super::SourceAdmissionError> {
        Self::with_sources_and_targets([self.clone()], [], |_, _| Ok(()))
    }

    /// Validate both immutable source DAGs and actual lexical custody under one
    /// total order of issuer locks. Inner validators never acquire issuer locks.
    pub(crate) fn with_sources_and_targets<T>(
        originals: impl IntoIterator<Item = Arc<Self>>,
        targets: impl IntoIterator<Item = Arc<RuntimeLexicalScopeLease>>,
        action: impl FnOnce(
            &[Arc<Self>],
            &[Arc<RuntimeLexicalScopeLease>],
        ) -> Result<T, super::SourceAdmissionError>,
    ) -> Result<T, super::SourceAdmissionError> {
        fn source_dag(
            source: Arc<RuntimeOriginalSource>,
            sources: &mut Vec<Arc<RuntimeOriginalSource>>,
            metrics: &mut super::source_admission::SourceTraversalMetrics,
        ) {
            if metrics.contains(sources, |held| Arc::ptr_eq(held, &source)) {
                return;
            }
            metrics.edges(source.prerequisites.len());
            for prerequisite in &source.prerequisites {
                source_dag(prerequisite.clone(), sources, metrics);
            }
            sources.push(source);
            metrics.node();
        }
        fn lexical_dag(
            lease: Arc<RuntimeLexicalScopeLease>,
            leases: &mut Vec<Arc<RuntimeLexicalScopeLease>>,
            metrics: &mut super::source_admission::SourceTraversalMetrics,
        ) {
            if metrics.contains(leases, |held| Arc::ptr_eq(held, &lease)) {
                return;
            }
            metrics.edges(lease.prerequisites.len());
            for prerequisite in &lease.prerequisites {
                lexical_dag(prerequisite.clone(), leases, metrics);
            }
            leases.push(lease);
            metrics.node();
        }
        use tidepool_toolchain::timing::{HostWorkCounter as Counter, InvocationTiming};
        let mut timing = tidepool_toolchain::timing::host_work_is_observed()
            .then(|| InvocationTiming::start_scoped("runtime.source_custody", "source_walk"));
        let mut source_metrics = super::source_admission::SourceTraversalMetrics::new([
            Counter::SourceDagNode,
            Counter::SourceDagEdge,
            Counter::SourceDagDuplicate,
            Counter::SourceDagMembershipComparison,
        ]);
        let mut lexical_metrics = super::source_admission::SourceTraversalMetrics::new([
            Counter::LexicalDagNode,
            Counter::LexicalDagEdge,
            Counter::LexicalDagDuplicate,
            Counter::LexicalDagMembershipComparison,
        ]);
        let mut sources = Vec::new();
        for source in originals {
            source_dag(source, &mut sources, &mut source_metrics);
        }
        if let Some(timing) = &mut timing {
            timing.advance("lexical_walk");
        }
        let mut leases = Vec::new();
        for target in targets {
            lexical_dag(target, &mut leases, &mut lexical_metrics);
        }
        if let Some(timing) = &mut timing {
            timing.advance("target_source_walk");
        }
        for lease in &leases {
            source_dag(
                lease.original_source.clone(),
                &mut sources,
                &mut source_metrics,
            );
        }
        if let Some(timing) = &mut timing {
            timing.advance("gather_issuers");
        }
        let mut owners = sources
            .iter()
            .map(|source| source.owner.clone())
            .chain(leases.iter().map(|lease| lease.owner.clone()))
            .collect::<Vec<_>>();
        owners.sort_unstable_by_key(|owner| owner.identity());
        owners.dedup_by(|a, b| Arc::ptr_eq(a, b));
        if let Some(timing) = &mut timing {
            timing.advance("issuer_lock_wait");
        }
        let _issuance = owners
            .iter()
            .map(|owner| owner.source_issuance.read())
            .collect::<Vec<_>>();
        if let Some(timing) = &mut timing {
            timing.advance("pre_validate");
        }
        let validate = || {
            for source in &sources {
                source.validate_local_source_issuer()?;
            }
            for lease in &leases {
                lease.validate_local_source_issuer()?;
            }
            Ok::<_, super::SourceAdmissionError>(())
        };
        validate()?;
        if let Some(timing) = &mut timing {
            timing.advance("action");
        }
        let result = action(&sources, &leases)?;
        if let Some(timing) = &mut timing {
            timing.advance("post_validate");
        }
        validate()?;
        if let Some(timing) = timing {
            timing.finish(true);
        }
        Ok(result)
    }

    pub fn retain_unconfirmed_source_custody(self: &Arc<Self>) {
        for prerequisite in &self.prerequisites {
            prerequisite.retain_unconfirmed_source_custody();
        }
        let Some(custody) = self.owner.uncertain_scopes.upgrade() else {
            return;
        };
        let _issuance = self.owner.source_issuance.read();
        let canonical = self
            .owner
            .session_live
            .load(std::sync::atomic::Ordering::Acquire)
            && self
                .owner
                .lexical_leases
                .lock()
                .get(&self.scope)
                .is_some_and(|record| {
                    record
                        .original_source
                        .as_ref()
                        .and_then(std::sync::Weak::upgrade)
                        .is_some_and(|source| Arc::ptr_eq(&source, self))
                });
        let mut held = custody.lock();
        if canonical
            && !held
                .originals
                .iter()
                .any(|source| Arc::ptr_eq(source, self))
        {
            held.originals.push(self.clone());
        }
    }

    pub fn with_open_target<T>(
        self: &Arc<Self>,
        target: &Arc<RuntimeLexicalScopeLease>,
        action: impl FnOnce() -> T,
    ) -> Result<T, super::SourceAdmissionError> {
        Self::with_sources_and_targets([self.clone()], [target.clone()], |sources, _| {
            super::RuntimeSourceAdmission::with_open_admissions(
                sources.iter().map(|source| source.source_admission()),
                action,
            )
        })
    }

    pub fn with_open_source_admission<T>(
        self: &Arc<Self>,
        action: impl FnOnce() -> T,
    ) -> Result<T, super::SourceAdmissionError> {
        Self::with_sources_and_targets([self.clone()], [], |sources, _| {
            super::RuntimeSourceAdmission::with_open_admissions(
                sources.iter().map(|source| source.source_admission()),
                action,
            )
        })
    }

    pub fn admit_source(
        self: &Arc<Self>,
    ) -> Result<super::RuntimeSourceLeaseClaim, super::SourceAdmissionError> {
        Self::with_sources_and_targets([self.clone()], [], |sources, targets| {
            super::RuntimeSourceLeaseClaim::admit(sources, targets)
        })
    }

    pub fn source_admission(&self) -> &super::RuntimeSourceAdmission {
        &self.source_admission
    }
    pub fn scope(&self) -> ScopeId {
        self.scope
    }
}

impl std::fmt::Debug for RuntimeOriginalSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RuntimeOriginalSource")
            .field("scope", &self.scope)
            .finish_non_exhaustive()
    }
}

impl Drop for RuntimeOriginalSource {
    fn drop(&mut self) {
        self.owner
            .retired
            .lock()
            .push(RuntimeAdmissionRelease::OriginalSource {
                scope: self.scope,
                owner_epoch: self.owner_epoch,
            });
    }
}

/// Synchronous exclusion with registrations. Unknown commit or unwinding
/// invalidates the preflighted epoch before the writer unlocks; only an actual
/// no-effects refusal preserves old authority. This never issues readiness.
pub(super) struct RuntimeSourceTransition<'a> {
    owner: &'a RuntimeAdmissionOwner,
    unknown_epoch: std::cell::Cell<Option<u64>>,
}
impl RuntimeSourceTransition<'_> {
    pub(super) fn advance_epoch(&self, next: u64) {
        self.owner
            .epoch
            .store(next, std::sync::atomic::Ordering::Release);
    }
    pub(super) fn refused(&self) {
        self.unknown_epoch.set(None);
    }
}
impl Drop for RuntimeSourceTransition<'_> {
    fn drop(&mut self) {
        if let Some(next) = self.unknown_epoch.get() {
            self.advance_epoch(next);
        }
    }
}

impl RuntimeAdmissionOwner {
    pub(super) fn identity(&self) -> uuid::Uuid {
        self.identity
    }
    pub(super) fn epoch(&self) -> u64 {
        self.epoch.load(std::sync::atomic::Ordering::Acquire)
    }
    pub(super) fn new(
        uncertain_scopes: &Arc<parking_lot::Mutex<RuntimeUnconfirmedSourceCustody>>,
    ) -> Self {
        Self {
            identity: uuid::Uuid::new_v4(),
            epoch: std::sync::atomic::AtomicU64::new(0),
            source_issuance: parking_lot::RwLock::new(()),
            retired: parking_lot::Mutex::new(Vec::new()),
            lexical_leases: parking_lot::Mutex::new(BTreeMap::new()),
            session_live: std::sync::atomic::AtomicBool::new(true),
            uncertain_scopes: Arc::downgrade(uncertain_scopes),
        }
    }
    pub(super) fn with_source_transition<T>(
        &self,
        action: impl FnOnce(&RuntimeSourceTransition<'_>) -> T,
    ) -> T {
        let _issuance = self.source_issuance.write();
        let transition = RuntimeSourceTransition {
            owner: self,
            unknown_epoch: std::cell::Cell::new(None),
        };
        action(&transition)
    }
    pub(super) fn with_source_owner_transfer<T>(
        &self,
        next: u64,
        action: impl FnOnce(&RuntimeSourceTransition<'_>) -> T,
    ) -> T {
        let _issuance = self.source_issuance.write();
        let transition = RuntimeSourceTransition {
            owner: self,
            unknown_epoch: std::cell::Cell::new(Some(next)),
        };
        action(&transition)
    }
    pub(super) fn seal_session(&self) {
        let _issuance = self.source_issuance.write();
        self.session_live
            .store(false, std::sync::atomic::Ordering::Release);
        self.lexical_leases.lock().clear();
    }
}

/// Shared exact lexical lifetime, issued by its existing runtime owner.
/// The detached scope retains the binding and native shares captured at mint.
pub struct RuntimeLexicalScopeLease {
    owner: Arc<RuntimeAdmissionOwner>,
    owner_epoch: u64,
    scope: ScopeId,
    original_source: Arc<RuntimeOriginalSource>,
    source_admission: super::RuntimeSourceAdmission,
    prerequisites: Vec<Arc<RuntimeLexicalScopeLease>>,
    private_lifecycle: OnceLock<std::sync::Weak<parking_lot::Mutex<PrivateExecutionState>>>,
}

/// One captured environment with distinct token-root and admitted-capsule
/// lifetimes. The issuer captures both under the same checkout; disposing the
/// token root must leave already-admitted capsule shares usable.
pub struct CapturedCheckpointScope {
    retained_disposal: RuntimeScopeDisposal,
    retained_capsule: Arc<RuntimeLexicalScopeLease>,
}

impl std::fmt::Debug for CapturedCheckpointScope {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("CapturedCheckpointScope")
            .field("token_root", &self.retained_disposal)
            .field("retained_capsule", &self.retained_capsule)
            .finish()
    }
}

impl CapturedCheckpointScope {
    pub fn captured_scope(&self) -> ScopeId {
        self.retained_disposal.scope()
    }

    pub fn retained_capsule(&self) -> &Arc<RuntimeLexicalScopeLease> {
        &self.retained_capsule
    }

    pub fn into_disposal(self) -> RuntimeScopeDisposal {
        self.retained_disposal
    }
}

/// An owning capture seals the parent's environment, rather than borrowing
/// the parent's retiring canonical node. External prerequisites remain exact.
struct CheckpointSnapshotSource {
    parent: Option<Arc<RuntimeLexicalScopeLease>>,
    parent_source: Option<Arc<RuntimeOriginalSource>>,
    gate: Option<super::RuntimeSourceAdmission>,
    lexical: Vec<Arc<RuntimeLexicalScopeLease>>,
    sources: Vec<Arc<RuntimeOriginalSource>>,
}

impl CheckpointSnapshotSource {
    fn validate(&self) -> Result<(), SessionError> {
        RuntimeOriginalSource::with_sources_and_targets(
            self.parent_source
                .iter()
                .chain(self.sources.iter())
                .cloned(),
            self.parent.iter().chain(self.lexical.iter()).cloned(),
            |_, _| Ok(()),
        )
        .map_err(SessionError::from)
    }
}

/// Issued only with a newly captured token root. A scope id or an installation
/// lease cannot be converted into disposal authority.
#[must_use]
pub struct RuntimeScopeDisposal {
    scope: ScopeId,
    stamp: super::OwnerStamp,
    retired: Option<super::ScopeRetirement>,
}

impl std::fmt::Debug for RuntimeScopeDisposal {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("RuntimeScopeDisposal")
            .field("scope", &self.scope)
            .field("retired", &self.retired)
            .finish_non_exhaustive()
    }
}

impl RuntimeScopeDisposal {
    pub fn scope(&self) -> ScopeId {
        self.scope
    }

    pub fn owner_stamp(&self) -> &super::OwnerStamp {
        &self.stamp
    }

    pub fn retirement_receipt(&self) -> Option<super::ScopeRetirement> {
        self.retired
    }
}

static_assertions::assert_not_impl_any!(RuntimeScopeDisposal: Clone, Copy);
static_assertions::assert_not_impl_any!(CapturedCheckpointScope: Clone, Copy);

#[derive(Clone, Copy)]
pub(super) enum CompilerWorldAdmission {
    Install,
    Observe,
}

impl RuntimeLexicalScopeLease {
    /// The incarnation retained when this resource was issued. Cleanup must
    /// not refresh it from the session's current epoch.
    pub fn owner_stamp(&self) -> super::OwnerStamp {
        super::OwnerStamp {
            owner: self.owner.clone(),
            epoch: self.owner_epoch,
        }
    }

    pub(super) fn with_compiler_world_admission<T>(
        &self,
        world: &Arc<tidepool_toolchain::compiler_world::CompilerWorld>,
        admission: CompilerWorldAdmission,
        action: impl FnOnce(bool) -> T,
    ) -> Result<T, SessionError> {
        let Some(private) = self.private_lifecycle.get() else {
            return Ok(action(true));
        };
        // Private observation consumes its exact source/target/base witness
        // without installing a World or reopening the producing execution.
        if matches!(admission, CompilerWorldAdmission::Observe) {
            return Ok(action(false));
        }
        let private = private
            .upgrade()
            .ok_or(SessionError::StaleStagedDeclaration)?;
        let state = private.lock();
        if state.phase != PrivateExecutionPhase::Open {
            return Err(SessionError::StaleStagedDeclaration);
        }
        let install = match admission {
            CompilerWorldAdmission::Observe => false,
            CompilerWorldAdmission::Install => {
                let same_predecessor = match &state.authored {
                    PrivateAuthoredProgram::Ready(frontier) => frontier.matches_world(world),
                    PrivateAuthoredProgram::Active { predecessor, .. } => {
                        Arc::ptr_eq(predecessor, world)
                    }
                    PrivateAuthoredProgram::Failed
                    | PrivateAuthoredProgram::ReturnedAfterRetirement { .. }
                    | PrivateAuthoredProgram::Superseded(_) => false,
                };
                if !same_predecessor {
                    return Err(SessionError::StaleStagedDeclaration);
                }
                true
            }
        };
        Ok(action(install))
    }

    pub fn original_source(&self) -> &Arc<RuntimeOriginalSource> {
        &self.original_source
    }
    fn validate_local_source_issuer(&self) -> Result<(), super::SourceAdmissionError> {
        if self.owner_epoch != self.owner.epoch() || !self.has_live_canonical_custody() {
            return Err(super::SourceAdmissionError::StaleSourceLease);
        }
        Ok(())
    }

    fn has_live_canonical_custody(&self) -> bool {
        self.owner
            .session_live
            .load(std::sync::atomic::Ordering::Acquire)
            && self
                .owner
                .lexical_leases
                .lock()
                .get(&self.scope)
                .is_some_and(|record| {
                    record.lexical_live
                        && record.source_admission.same_owner(&self.source_admission)
                        && record
                            .lease
                            .as_ref()
                            .and_then(std::sync::Weak::upgrade)
                            .is_some_and(|lease| std::ptr::eq(lease.as_ref(), self))
                })
    }

    pub fn validate_lexical_issuer(&self) -> Result<(), super::SourceAdmissionError> {
        let _issuance = self.owner.source_issuance.read();
        self.validate_local_source_issuer()?;
        drop(_issuance);
        for prerequisite in &self.prerequisites {
            prerequisite.validate_lexical_issuer()?;
        }
        Ok(())
    }

    pub fn prerequisites(&self) -> &[Arc<Self>] {
        &self.prerequisites
    }

    /// Exact leases form an immutable DAG. Custody is distinct from gate identity:
    /// two scopes sharing one gate still retain two native/binding roots.
    // Order: transaction holds / actor World accounting, then issuer read
    // guards sorted by UUID, then gate state. No guard crosses END or await.
    pub(super) fn with_source_leases<T>(
        roots: impl IntoIterator<Item = Arc<Self>>,
        action: impl FnOnce(&[Arc<Self>]) -> Result<T, super::SourceAdmissionError>,
    ) -> Result<T, super::SourceAdmissionError> {
        RuntimeOriginalSource::with_sources_and_targets([], roots, |_, leases| action(leases))
    }

    pub fn with_open_source_admission<T>(
        self: &Arc<Self>,
        action: impl FnOnce() -> T,
    ) -> Result<T, super::SourceAdmissionError> {
        RuntimeOriginalSource::with_sources_and_targets([], [self.clone()], |sources, _| {
            super::RuntimeSourceAdmission::with_open_admissions(
                sources.iter().map(|source| source.source_admission()),
                action,
            )
        })
    }

    pub fn admit_source(
        self: &Arc<Self>,
    ) -> Result<super::RuntimeSourceLeaseClaim, super::SourceAdmissionError> {
        RuntimeOriginalSource::with_sources_and_targets([], [self.clone()], |sources, leases| {
            super::RuntimeSourceLeaseClaim::admit(sources, leases)
        })
    }

    /// Retain each admitted exact scope in its own session until explicit scope
    /// retirement or teardown. A later epoch change removes authority, not an
    /// already earned uncertain native obligation.
    pub fn retain_unconfirmed_source_custody(self: &Arc<Self>) {
        for prerequisite in &self.prerequisites {
            prerequisite.retain_unconfirmed_source_custody();
        }
        let Some(custody) = self.owner.uncertain_scopes.upgrade() else {
            return;
        };
        let _issuance = self.owner.source_issuance.read();
        let mut held = custody.lock();
        if self.has_live_canonical_custody()
            && !held.targets.iter().any(|lease| Arc::ptr_eq(lease, self))
        {
            held.targets.push(self.clone());
        }
    }

    pub fn source_admission(&self) -> &super::RuntimeSourceAdmission {
        &self.source_admission
    }
    pub fn scope(&self) -> ScopeId {
        self.scope
    }
}
impl std::fmt::Debug for RuntimeLexicalScopeLease {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RuntimeLexicalScopeLease")
            .field("scope", &self.scope)
            .finish_non_exhaustive()
    }
}
/// Sole pre-reservation disposal right for a freshly issued notebook source.
/// Observing or cloning its lease does not grant this right.
#[must_use]
pub struct UnpublishedNotebookScope {
    lease: Option<Arc<RuntimeLexicalScopeLease>>,
}

/// Neutral custody after the actual publication owner has fenced this source.
/// Dropping this value cannot retire a possibly visible generation.
#[must_use]
pub struct ReservedNotebookScope {
    lease: Option<Arc<RuntimeLexicalScopeLease>>,
    attempt: u64,
}

impl UnpublishedNotebookScope {
    pub fn lease(&self) -> &Arc<RuntimeLexicalScopeLease> {
        self.lease
            .as_ref()
            .expect("unpublished notebook owns its lease")
    }

    pub fn into_reserved(
        mut self,
        fence: &super::RuntimeSourceFence,
    ) -> Result<ReservedNotebookScope, (Self, super::SourceAdmissionError)> {
        let attempt = match fence.reservation_for(self.lease()) {
            Ok(attempt) => attempt,
            Err(error) => return Err((self, error)),
        };
        Ok(ReservedNotebookScope {
            lease: self.lease.take(),
            attempt,
        })
    }
}

impl Drop for UnpublishedNotebookScope {
    fn drop(&mut self) {
        if let Some(lease) = self.lease.take() {
            // Cut off only the new unpublished source. Physical resources stay
            // behind actual compiler/continuation holds and the existing reaper.
            lease.source_admission.retire_scope(lease.scope);
            drop(lease);
        }
    }
}

impl ReservedNotebookScope {
    fn validate(
        &self,
        witness: &super::OwnSourceFenceReopened,
    ) -> Result<(), super::SourceAdmissionError> {
        let Some(lease) = &self.lease else {
            return Err(super::SourceAdmissionError::StaleFence);
        };
        if !witness.matches(lease.source_admission(), self.attempt) {
            return Err(super::SourceAdmissionError::StaleFence);
        }
        Ok(())
    }

    pub fn settle_published(
        &mut self,
        witness: &super::ConfirmedSourcePublication,
    ) -> Result<(), super::SourceAdmissionError> {
        let Some(lease) = &self.lease else {
            return Err(super::SourceAdmissionError::StaleFence);
        };
        if !witness.matches(lease.source_admission(), self.attempt) {
            return Err(super::SourceAdmissionError::StaleFence);
        }
        drop(self.lease.take());
        Ok(())
    }

    /// Cut off this own reopened source. Only the publication guard's known
    /// nonpublication branch may invoke this; the witness proves exact reopen,
    /// not the absence of publication or physical cleanup.
    pub fn close_reopened_source(
        &mut self,
        witness: &super::OwnSourceFenceReopened,
    ) -> Result<(), super::SourceAdmissionError> {
        self.validate(witness)?;
        witness.discard_unpublished()?;
        drop(self.lease.take());
        Ok(())
    }
}

static_assertions::assert_not_impl_any!(UnpublishedNotebookScope: Clone, Copy);
static_assertions::assert_not_impl_any!(ReservedNotebookScope: Clone, Copy);

impl Drop for RuntimeLexicalScopeLease {
    fn drop(&mut self) {
        self.owner
            .retired
            .lock()
            .push(RuntimeAdmissionRelease::Lexical {
                scope: self.scope,
                owner_epoch: self.owner_epoch,
            });
    }
}

/// Exact injected interface bytes captured by the runtime owner. These
/// snapshots travel with an admission rather than being re-read from a mutable
/// session include tree when the compiler offer runs off checkout.
#[derive(Clone, Debug)]
pub struct AdmittedValueInterface {
    snapshot: ValueInterfaceSnapshot,
    checked_artifact: Arc<tidepool_toolchain::checked_cell::CheckedValueArtifact>,
}

/// Byte identity used by the immutable interface sequence. It carries no authority.
#[derive(Clone, Debug)]
struct ValueInterfaceSnapshot {
    module: tidepool_repr::SessionModule,
    bytes: Arc<[u8]>,
}

impl AsRef<ValueInterfaceSnapshot> for AdmittedValueInterface {
    fn as_ref(&self) -> &ValueInterfaceSnapshot {
        &self.snapshot
    }
}

#[cfg(test)]
impl AsRef<ValueInterfaceSnapshot> for ValueInterfaceSnapshot {
    fn as_ref(&self) -> &Self {
        self
    }
}

fn frame_native_identity(hash: &mut blake3::Hasher, identity: &SymbolIdentity) {
    for part in [
        identity.unit.as_bytes(),
        identity.module.as_bytes(),
        identity.namespace.as_bytes(),
        identity.occurrence.as_bytes(),
    ] {
        hash.update(&(part.len() as u64).to_le_bytes());
        hash.update(part);
    }
    match &identity.record_parent {
        None => {
            hash.update(&[0]);
        }
        Some(parent) => {
            hash.update(&[1]);
            hash.update(&(parent.len() as u64).to_le_bytes());
            hash.update(parent.as_bytes());
        }
    }
}

/// Interfaces retain compiler-owned byte Arcs. Each successful item appends
/// one immutable delta; its commitment binds ordered exact module membership
/// without copying or rehashing the preceding interfaces.
#[derive(Clone, Debug)]
struct CheckedInterfaces<I = AdmittedValueInterface> {
    base: Arc<[I]>,
    tail: Option<Arc<CheckedInterfaceDelta<I>>>,
    commitment: [u8; 32],
    #[cfg(test)]
    bytes_hashed: Arc<std::sync::atomic::AtomicUsize>,
}
#[derive(Debug)]
struct CheckedInterfaceDelta<I = AdmittedValueInterface> {
    previous: Option<Arc<CheckedInterfaceDelta<I>>>,
    interface: I,
}
impl<I> Drop for CheckedInterfaceDelta<I> {
    fn drop(&mut self) {
        let mut previous = self.previous.take();
        while let Some(parent) = previous {
            let Some(mut delta) = Arc::into_inner(parent) else {
                break;
            };
            previous = delta.previous.take();
        }
    }
}
impl<I: Clone + AsRef<ValueInterfaceSnapshot>> CheckedInterfaces<I> {
    fn base(interfaces: &[I]) -> (Self, std::collections::BTreeMap<u64, [u8; 32]>) {
        let mut index = std::collections::BTreeMap::new();
        let mut commitment = *blake3::hash(b"TidepoolCheckedInterfaces1").as_bytes();
        for interface in interfaces {
            let interface = interface.as_ref();
            let digest = *blake3::hash(&interface.bytes).as_bytes();
            index.insert(interface.module.gen.0, digest);
            commitment = Self::extend_commitment(commitment, interface.module, digest);
        }
        (
            Self {
                base: Arc::from(interfaces),
                tail: None,
                commitment,
                #[cfg(test)]
                bytes_hashed: Arc::new(std::sync::atomic::AtomicUsize::new(
                    interfaces
                        .iter()
                        .map(|interface| interface.as_ref().bytes.len())
                        .sum(),
                )),
            },
            index,
        )
    }
    fn interface_digest(&self, bytes: &[u8]) -> [u8; 32] {
        #[cfg(test)]
        self.bytes_hashed
            .fetch_add(bytes.len(), std::sync::atomic::Ordering::Relaxed);
        *blake3::hash(bytes).as_bytes()
    }
    fn extend_commitment(
        previous: [u8; 32],
        module: tidepool_repr::SessionModule,
        digest: [u8; 32],
    ) -> [u8; 32] {
        let mut hash = blake3::Hasher::new();
        hash.update(b"TidepoolCheckedInterfaceDelta1");
        hash.update(&previous);
        hash.update(&module.gen.0.to_le_bytes());
        hash.update(&digest);
        *hash.finalize().as_bytes()
    }
    fn append(&self, interface: I, digest: [u8; 32]) -> Self {
        Self {
            base: self.base.clone(),
            commitment: Self::extend_commitment(self.commitment, interface.as_ref().module, digest),
            #[cfg(test)]
            bytes_hashed: self.bytes_hashed.clone(),
            tail: Some(Arc::new(CheckedInterfaceDelta {
                previous: self.tail.clone(),
                interface,
            })),
        }
    }
    fn iter(&self) -> impl Iterator<Item = &I> {
        let mut suffix = Vec::new();
        let mut node = self.tail.as_deref();
        while let Some(delta) = node {
            suffix.push(&delta.interface);
            node = delta.previous.as_deref();
        }
        self.base.iter().chain(suffix.into_iter().rev())
    }
}

/// Only resident settlement can extend this same-cell execution prefix.
/// Snapshots remain immutable while compilation runs off checkout.
#[derive(Debug)]
pub struct RuntimeCheckedPrefix {
    started: super::turn::StartedCellProgram,
    admission: Arc<RuntimeCellAdmission>,
    first_item: tidepool_toolchain::checked_cell::ExactCheckedItem,
    program: Arc<tidepool_toolchain::checked_cell::CellProgram>,
    state: parking_lot::Mutex<RuntimeCheckedState>,
    #[cfg(test)]
    reentry_admission_gate: parking_lot::Mutex<Option<ReentryAdmissionGate>>,
    #[cfg(test)]
    child_completion_gate: parking_lot::Mutex<Option<ChildCompletionGate>>,
}

#[cfg(test)]
#[derive(Debug)]
struct ChildCompletionGate {
    reached: std::sync::mpsc::SyncSender<()>,
    released: std::sync::mpsc::Receiver<()>,
}

#[cfg(test)]
pub(in crate::session) struct ChildCompletionTestControl {
    reached: std::sync::mpsc::Receiver<()>,
    release: std::sync::mpsc::SyncSender<()>,
}

#[cfg(test)]
impl ChildCompletionTestControl {
    pub(in crate::session) fn wait_until_completion(&self) {
        self.reached
            .recv_timeout(std::time::Duration::from_secs(30))
            .expect("child reaches post-native completion admission");
    }

    pub(in crate::session) fn release(self) {
        self.release
            .send(())
            .expect("child retains completion admission cut");
    }
}

#[cfg(test)]
#[derive(Debug)]
struct ReentryAdmissionGate {
    reached: std::sync::mpsc::SyncSender<()>,
    released: std::sync::mpsc::Receiver<()>,
}

#[cfg(test)]
pub(in crate::session) struct ReentryAdmissionTestControl {
    reached: std::sync::mpsc::Receiver<()>,
    release: std::sync::mpsc::SyncSender<()>,
}

#[cfg(test)]
impl ReentryAdmissionTestControl {
    pub(in crate::session) fn wait_until_reentry(&self) {
        self.reached
            .recv_timeout(std::time::Duration::from_secs(30))
            .expect("reentry reaches its admission cut");
    }

    pub(in crate::session) fn release(self) {
        self.release
            .send(())
            .expect("reentry retains its admission cut");
    }
}

#[derive(Debug)]
struct RuntimeCheckedState {
    phase: CellPhase,
    interface_index: std::collections::BTreeMap<u64, [u8; 32]>,
}

#[derive(Debug)]
enum CellPhase {
    Ready(Arc<RuntimeCheckedPrefixSnapshot>),
    Reserved(Arc<CheckedItemReservation>),
    Running(Arc<RunningCheckedItem>),
    Parked(Arc<RunningCheckedItem>),
    Capturing(Arc<RunningCheckedItem>),
    Complete(Arc<RuntimeCheckedPrefixSnapshot>),
    TerminalPrefix(Arc<RuntimeCheckedPrefixSnapshot>),
    HostConstructorConsumed(Arc<RuntimeCheckedPrefixSnapshot>),
    Failed(Arc<RuntimeCheckedPrefixSnapshot>),
    ReturnedAfterRetirement(Arc<RuntimeCheckedPrefixSnapshot>),
}

#[derive(Debug)]
struct RunningCheckedItem {
    reservation: Arc<CheckedItemReservation>,
    retirement: OnceLock<super::RuntimeSourceRetirementProof>,
    execution: Arc<tidepool_toolchain::checked_cell::ExactCompiledItem>,
}

impl RuntimeCheckedState {
    fn can_abort_after_source_retirement(&self) -> bool {
        matches!(
            self.phase,
            CellPhase::Ready(_) | CellPhase::Reserved(_) | CellPhase::Failed(_)
        )
    }

    // Running, parked and capturing operations retain their affine completion
    // obligation. Their owner must settle that obligation before scope cleanup.
    fn abort_after_source_retirement(&mut self) {
        debug_assert!(self.can_abort_after_source_retirement());
        self.phase = CellPhase::Failed(self.snapshot().clone());
    }

    fn snapshot(&self) -> &Arc<RuntimeCheckedPrefixSnapshot> {
        match &self.phase {
            CellPhase::Ready(snapshot)
            | CellPhase::Complete(snapshot)
            | CellPhase::TerminalPrefix(snapshot)
            | CellPhase::HostConstructorConsumed(snapshot)
            | CellPhase::Failed(snapshot)
            | CellPhase::ReturnedAfterRetirement(snapshot) => snapshot,
            CellPhase::Reserved(ticket) => &ticket.snapshot,
            CellPhase::Running(ticket)
            | CellPhase::Parked(ticket)
            | CellPhase::Capturing(ticket) => &ticket.reservation.snapshot,
        }
    }

    fn reservation(&self) -> Option<&Arc<CheckedItemReservation>> {
        match &self.phase {
            CellPhase::Reserved(ticket) => Some(ticket),
            _ => None,
        }
    }

    fn running(&self) -> Option<&Arc<RunningCheckedItem>> {
        match &self.phase {
            CellPhase::Running(ticket)
            | CellPhase::Parked(ticket)
            | CellPhase::Capturing(ticket) => Some(ticket),
            _ => None,
        }
    }

    fn is_ready(&self) -> bool {
        matches!(self.phase, CellPhase::Ready(_))
    }

    fn begin_running(
        &mut self,
        execution: Arc<tidepool_toolchain::checked_cell::ExactCompiledItem>,
    ) -> Result<Arc<RunningCheckedItem>, SessionError> {
        let ticket = self
            .reservation()
            .cloned()
            .ok_or(super::SessionTransitionReason::WrongPhase)?;
        let running = Arc::new(RunningCheckedItem {
            reservation: ticket,
            retirement: OnceLock::new(),
            execution,
        });
        self.phase = CellPhase::Running(Arc::clone(&running));
        Ok(running)
    }

    fn commit(
        &mut self,
        snapshot: Arc<RuntimeCheckedPrefixSnapshot>,
        program: &tidepool_toolchain::checked_cell::CellProgram,
    ) {
        self.phase = if snapshot.compiler_prefix.next_item() == program.items().len() {
            CellPhase::Complete(snapshot)
        } else {
            CellPhase::Ready(snapshot)
        };
    }
}

impl Drop for RuntimeCheckedPrefix {
    fn drop(&mut self) {
        if let Some(private) = self.admission.private_execution() {
            private.fail_authored_program(self.admission.digest());
        }
    }
}

#[derive(Debug)]
struct CheckedItemReservation {
    snapshot: Arc<RuntimeCheckedPrefixSnapshot>,
    item: tidepool_toolchain::checked_cell::ExactCheckedItem,
    placement: tidepool_toolchain::checked_cell::CheckedPlannedCellSlot,
    digest: [u8; 32],
}

/// Runtime-owned exact item and value identity reserved before compilation.
#[derive(Debug)]
pub struct RuntimeCheckedItemAdmission {
    prefix: Arc<RuntimeCheckedPrefix>,
    ticket: Arc<CheckedItemReservation>,
}

/// Own the synchronous start obligation, independently of shared item facts.
pub(super) struct ReservedCheckedItemStart {
    admission: Option<Arc<RuntimeCheckedItemAdmission>>,
}

impl ReservedCheckedItemStart {
    pub(super) fn admission(&self) -> &Arc<RuntimeCheckedItemAdmission> {
        self.admission
            .as_ref()
            .expect("an owned checked item start")
    }

    fn into_admission(mut self) -> Arc<RuntimeCheckedItemAdmission> {
        self.admission.take().expect("an owned checked item start")
    }
}

impl Drop for ReservedCheckedItemStart {
    fn drop(&mut self) {
        let Some(admission) = &self.admission else {
            return;
        };
        let prefix = &admission.prefix;
        let mut state = prefix.state.lock();
        if !matches!(&state.phase, CellPhase::Reserved(current)
            if Arc::ptr_eq(current, &admission.ticket)
                && Arc::ptr_eq(&current.snapshot, admission.snapshot()))
        {
            return;
        }
        let mut private = prefix
            .admission
            .private_execution()
            .map(|private| private.state.lock());
        state.phase = CellPhase::Failed(admission.snapshot().clone());
        let displaced = private.as_mut().and_then(|private| {
            matches!(&private.authored,
                PrivateAuthoredProgram::Active { prefix: active, admission_digest, .. }
                    if active.ptr_eq(&Arc::downgrade(prefix))
                        && *admission_digest == prefix.admission.digest())
            .then(|| std::mem::replace(&mut private.authored, PrivateAuthoredProgram::Failed))
        });
        drop(private);
        drop(state);
        drop(displaced);
    }
}

static_assertions::assert_not_impl_any!(ReservedCheckedItemStart: Clone, Copy);

impl RuntimeCheckedItemAdmission {
    pub fn prefix(&self) -> &Arc<RuntimeCheckedPrefix> {
        &self.prefix
    }
    pub fn snapshot(&self) -> &Arc<RuntimeCheckedPrefixSnapshot> {
        &self.ticket.snapshot
    }
    pub fn item(&self) -> &tidepool_toolchain::checked_cell::ExactCheckedItem {
        &self.ticket.item
    }
    pub fn placement(&self) -> &tidepool_toolchain::checked_cell::CheckedPlannedCellSlot {
        &self.ticket.placement
    }
    pub fn generation(&self) -> Option<Generation> {
        self.placement().generation().map(Generation)
    }
    pub fn value_generation(&self) -> Result<Generation, SessionError> {
        self.placement()
            .value_generation()
            .map(Generation)
            .map_err(SessionError::from)
    }
    pub fn digest(&self) -> [u8; 32] {
        self.ticket.digest
    }
}

#[derive(Clone, Debug)]
pub struct RuntimeCheckedPrefixSnapshot {
    world: Arc<tidepool_toolchain::compiler_world::CompilerWorld>,
    key: super::persistent::CompileViewKey,
    session_root: PathBuf,
    visibility: PublicVisibilitySnapshot,
    interfaces: CheckedInterfaces,
    scoped_inputs: ScopedResolvedInputs,
    compiler_prefix: tidepool_toolchain::checked_cell::ExactCompiledPrefix,
    digest: [u8; 32],
}

impl RuntimeCheckedPrefixSnapshot {
    pub fn world(&self) -> &Arc<tidepool_toolchain::compiler_world::CompilerWorld> {
        &self.world
    }
    pub fn session_root(&self) -> &std::path::Path {
        &self.session_root
    }
    fn is_current(&self, session: &PersistentSession, scope: ScopeId) -> bool {
        session.public_visibility_snapshot_in(scope).as_ref() == Some(&self.visibility)
            && session.compile_view_key_in(scope).as_ref() == Some(&self.key)
    }
    fn is_current_predecessor(
        &self,
        admission: &RuntimeCellAdmission,
        session: &PersistentSession,
        scope: ScopeId,
    ) -> bool {
        let private = admission
            .private_execution()
            .map(|private| private.state.lock());
        self.is_current_predecessor_locked(admission, session, scope, private.as_deref())
    }

    fn is_current_predecessor_locked(
        &self,
        admission: &RuntimeCellAdmission,
        session: &PersistentSession,
        scope: ScopeId,
        private: Option<&PrivateExecutionState>,
    ) -> bool {
        let continuing = private.is_some_and(|state| {
            state.phase == PrivateExecutionPhase::Open
                && matches!(&state.authored, PrivateAuthoredProgram::Active { admission_digest, .. }
                    if *admission_digest == admission.digest())
        });
        if !continuing {
            return self.is_current(session, scope);
        }
        let (Ok(original), Ok(source)) = (
            admission.original_source(),
            admission.world_source_reference(),
        ) else {
            return false;
        };
        let Some(association) = session
            .lib()
            .tips
            .get(&scope)
            .and_then(|tip| tip.inspection_world.live())
        else {
            return false;
        };
        Arc::ptr_eq(&association.world, &self.world)
            && session.inspection_world_base_is_current(&association.base, source, &original)
            && association.base.target.matches(&admission._retained_scope)
    }

    pub fn interfaces(&self) -> impl Iterator<Item = &AdmittedValueInterface> {
        self.interfaces.iter()
    }
    pub fn native_shares(&self) -> &[SourceLeaseKey] {
        &self.visibility.source_instances
    }
    /// The original baseline remains available independently of settlements.
    pub fn admitted_retained_imports(&self) -> impl Iterator<Item = (&SymbolIdentity, u64)> {
        self.scoped_inputs.admitted_imports()
    }
    /// Only the admitted baseline and exports actually installed by this
    /// prefix's sealed native targets.
    pub fn actual_retained_imports(&self) -> impl Iterator<Item = (&SymbolIdentity, u64)> {
        self.scoped_inputs.imports()
    }
    /// Actual same-prefix bindings in completion order, for selecting native
    /// lexical winners from the exact installed targets.
    pub fn settled_native_bindings(
        &self,
    ) -> impl Iterator<Item = (&str, &SymbolIdentity, u64, u64)> {
        self.scoped_inputs.settled_bindings()
    }
    pub fn compiler_prefix(&self) -> &tidepool_toolchain::checked_cell::ExactCompiledPrefix {
        &self.compiler_prefix
    }
    pub fn digest(&self) -> [u8; 32] {
        self.digest
    }
}

impl RuntimeCheckedPrefix {
    #[cfg(test)]
    pub(in crate::session) fn pause_next_child_completion(&self) -> ChildCompletionTestControl {
        let (reached, reached_rx) = std::sync::mpsc::sync_channel(1);
        let (release, released) = std::sync::mpsc::sync_channel(1);
        assert!(self
            .child_completion_gate
            .lock()
            .replace(ChildCompletionGate { reached, released })
            .is_none());
        ChildCompletionTestControl {
            reached: reached_rx,
            release,
        }
    }

    #[cfg(test)]
    pub(in crate::session) fn pause_next_reentry(&self) -> ReentryAdmissionTestControl {
        let (reached, reached_rx) = std::sync::mpsc::sync_channel(1);
        let (release, released) = std::sync::mpsc::sync_channel(1);
        let gate = ReentryAdmissionGate { reached, released };
        assert!(self.reentry_admission_gate.lock().replace(gate).is_none());
        ReentryAdmissionTestControl {
            reached: reached_rx,
            release,
        }
    }

    #[cfg(test)]
    fn wait_at_reentry_admission(&self) {
        let gate = self.reentry_admission_gate.lock().take();
        if let Some(gate) = gate {
            gate.reached
                .send(())
                .expect("reentry admission observer retained");
            gate.released
                .recv_timeout(std::time::Duration::from_secs(30))
                .expect("reentry admission cut released");
        }
    }

    pub(super) fn captured_source_origin(&self) -> &super::resident::CapturedSourceOrigin {
        self.started.captured_source_origin()
    }

    pub(super) fn historical_native_sources(&self) -> &super::resident::HistoricalNativeSources {
        &self.admission.compiler_basis.historical_native_sources
    }

    pub fn cell_program(&self) -> &Arc<tidepool_toolchain::checked_cell::CellProgram> {
        &self.program
    }
    pub fn admission(&self) -> &Arc<RuntimeCellAdmission> {
        &self.admission
    }
    pub fn snapshot(&self) -> Arc<RuntimeCheckedPrefixSnapshot> {
        self.state.lock().snapshot().clone()
    }

    pub(crate) fn start(
        self: &Arc<Self>,
        session: &PersistentSession,
        scope: ScopeId,
        execution: Arc<tidepool_toolchain::checked_cell::ExactCompiledItem>,
    ) -> Result<RunningCheckedTicket, SessionError> {
        if let Some(private) = self.admission.private_execution() {
            private.ensure_open()?;
        }
        self.started.checkpoint()?;
        session.validate_lexical_scope_lease(scope, &self.admission._retained_scope)?;
        {
            self.admission.original_source()?.validate_source_issuer()?;
        }
        let store = session.held_admission_store()?;
        let mut state = self.state.lock();
        let private_state = self
            .admission
            .private_execution()
            .map(|private| private.state.lock());
        let stale_reason = if self.admission.host_carrier().is_some() {
            Some(super::SessionTransitionReason::WrongPhase)
        } else if !self.admission.belongs_to(session) {
            Some(super::SessionTransitionReason::OwnerChanged)
        } else if self.admission.scope != scope {
            Some(super::SessionTransitionReason::ScopeRevoked)
        } else if state.running().is_some() {
            Some(super::SessionTransitionReason::WrongPhase)
        } else if state.reservation().is_none_or(|reservation| {
            reservation.item != *execution.item() || reservation.placement != *execution.placement()
        }) {
            Some(super::SessionTransitionReason::WrongPhase)
        } else if {
            self.program
                .items()
                .get(execution.item().index())
                .and_then(|item| item.native())
                .is_none_or(|native| !Arc::ptr_eq(native, &execution))
        } {
            Some(super::SessionTransitionReason::WrongPhase)
        } else if execution.item().admission_digest() != self.admission.digest() {
            Some(super::SessionTransitionReason::WrongPhase)
        } else if !state.snapshot().is_current_predecessor_locked(
            &self.admission,
            session,
            scope,
            private_state.as_deref(),
        ) {
            Some(super::SessionTransitionReason::PublicBaselineChanged)
        } else {
            None
        };
        if let Some(reason) = stale_reason {
            tracing::debug!(
                target: "tidepool::session::private_host_mount",
                ?reason,
                "checked prefix start refused"
            );
            return Err(reason.into());
        }
        execution
            .validate_runtime_admission(self.admission.digest())
            .map_err(|error| {
                tracing::debug!(
                    target: "tidepool::session::private_host_mount",
                    %error,
                    "checked execution runtime admission refused"
                );
                error
            })?;
        state
            .snapshot()
            .scoped_inputs
            .validate_item(session, execution.item())?;
        execution
            .validate_required_native_imports(state.snapshot().actual_retained_imports())
            .map_err(|error| {
                tracing::debug!(
                    target: "tidepool::session::private_host_mount",
                    %error,
                    "checked execution native imports refused"
                );
                error
            })?;
        execution
            .validate_settled_native_bindings(state.snapshot().settled_native_bindings())
            .map_err(|error| {
                tracing::debug!(
                    target: "tidepool::session::private_host_mount",
                    %error,
                    "checked execution native bindings refused"
                );
                error
            })?;
        // Appending checks the compiler-owned same-cell identity and order.
        validate_private_value_overlay(
            self,
            session,
            state.snapshot(),
            execution.private_value_overlay_binders(),
        )
        .map_err(|error| {
            tracing::debug!(
                target: "tidepool::session::private_host_mount",
                %error,
                "checked private value overlay refused"
            );
            error
        })?;
        // Immutable item membership was sealed by preparation. The phase
        // transition carries the exact reserved predecessor into execution.
        let admission = store
            .as_ref()
            .map(|store| store.begin_native_transition())
            .transpose()
            .map_err(|error| SessionError::RecoveryStore(Box::new(error)))?;
        let running = self.admission.with_open_sources(|| {
            if !state.snapshot().is_current_predecessor_locked(
                &self.admission,
                session,
                scope,
                private_state.as_deref(),
            ) {
                return Err(SessionError::StaleStagedDeclaration);
            }
            state.begin_running(execution)
        })??;
        let completion = Arc::new(CheckedTurnCompletion {
            prefix: self.clone(),
            running,
        });
        // Settlement may fail or unwind after the phase changed. Release the
        // phase lock before its existing failure guard can settle that state.
        drop(private_state);
        drop(state);
        let ticket = RunningCheckedTicket::new(Arc::clone(&completion));
        super::complete_native_transition(admission)?;
        Ok(ticket)
    }
}

fn validate_private_value_overlay<'a>(
    prefix: &RuntimeCheckedPrefix,
    session: &PersistentSession,
    snapshot: &RuntimeCheckedPrefixSnapshot,
    names: impl Iterator<Item = &'a str>,
) -> Result<(), SessionError> {
    if prefix.admission.private_execution().is_none() {
        return Ok(());
    }
    let names = names.collect::<std::collections::BTreeSet<_>>();
    // A native Value winner can hide a plain declaration Value head while
    // retaining its qualified original. Type-family members require their
    // complete certified export policy and remain conservatively refused.
    if super::paired_publication::declaration_value_members(
        session.lib(),
        snapshot.visibility.declaration_tip,
    )?
    .iter()
    .any(|name| names.contains(name.as_str()))
    {
        return Err(SessionError::UnsupportedPrivateValueReplacement);
    }
    Ok(())
}

/// Exact already-issued checked return selected while its source is open.
/// Weak references identify the existing affine owner without extending its lifetime.
#[derive(Clone, Debug)]
pub struct RuntimeCheckedReturnOwner {
    prefix: std::sync::Weak<RuntimeCheckedPrefix>,
    execution: std::sync::Weak<PrivateExecutionAdmission>,
    running: std::sync::Weak<RunningCheckedItem>,
    original: super::RuntimeSourceAdmission,
    admission_digest: [u8; 32],
}

impl RuntimeCheckedReturnOwner {
    pub(crate) fn matches_borrow(&self, borrow: &CheckedItemBorrow) -> bool {
        std::sync::Weak::ptr_eq(&self.prefix, &borrow.prefix)
            && std::sync::Weak::ptr_eq(&self.running, &Arc::downgrade(&borrow.running))
    }

    /// Keep the selected item and its private execution excluded until the
    /// source owner has committed both retirement and the item's grant.
    pub(super) fn with_retirement_grant<T>(
        &self,
        source: &super::RuntimeSourceAdmission,
        retire: impl FnOnce(CheckedReturnGrant<'_>) -> Result<T, super::SourceAdmissionError>,
    ) -> Result<T, super::SourceAdmissionError> {
        use super::SourceAdmissionError;
        if !self.original.same_owner(source) {
            return Err(SourceAdmissionError::DifferentOriginalSource);
        }
        let prefix = self
            .prefix
            .upgrade()
            .ok_or(SourceAdmissionError::StaleSourceLease)?;
        let execution = self
            .execution
            .upgrade()
            .ok_or(SourceAdmissionError::StaleSourceLease)?;
        let running = self
            .running
            .upgrade()
            .ok_or(SourceAdmissionError::StaleSourceLease)?;
        let prefix_state = prefix.state.lock();
        let private_state = execution.state.lock();
        if !self.matches_active(&prefix, &execution, &running, &prefix_state, &private_state) {
            return Err(SourceAdmissionError::StaleSourceLease);
        }
        let original = execution
            .original_source()
            .map_err(|_| SourceAdmissionError::StaleSourceLease)?;
        if !original.source_admission().same_owner(source) {
            return Err(SourceAdmissionError::DifferentOriginalSource);
        }
        RuntimeOriginalSource::with_sources_and_targets(
            [original],
            [
                execution.scope_lease.clone(),
                prefix.admission._retained_scope.clone(),
            ],
            |_, _| retire(CheckedReturnGrant { running: &running }),
        )
    }

    fn matches_active(
        &self,
        prefix: &Arc<RuntimeCheckedPrefix>,
        execution: &Arc<PrivateExecutionAdmission>,
        running: &Arc<RunningCheckedItem>,
        prefix_state: &RuntimeCheckedState,
        private_state: &PrivateExecutionState,
    ) -> bool {
        execution.owner_epoch == execution.owner.epoch()
            && Arc::ptr_eq(&prefix.admission.owner, &execution.owner)
            && prefix.admission.owner_epoch == execution.owner_epoch
            && prefix.admission.session == execution.session
            && execution.frozen_intent().is_none()
            && private_state.phase == PrivateExecutionPhase::Open
            && prefix.admission.digest() == self.admission_digest
            && prefix
                .admission
                .compiler_basis
                .original_source
                .source_admission()
                .same_owner(&self.original)
            && prefix.admission.scope == execution.private_scope()
            && prefix
                .admission
                .private_execution()
                .is_some_and(|actual| Arc::ptr_eq(actual, execution))
            && matches!(&private_state.authored, PrivateAuthoredProgram::Active { prefix: active, admission_digest, .. }
                if std::sync::Weak::ptr_eq(active, &self.prefix) && *admission_digest == self.admission_digest)
            && matches!(&prefix_state.phase, CellPhase::Parked(current) if Arc::ptr_eq(current, running))
            && running.retirement.get().is_none()
    }
}

/// Borrowed only while the prefix/private locks exclude every other grant writer.
pub(super) struct CheckedReturnGrant<'a> {
    running: &'a RunningCheckedItem,
}

impl CheckedReturnGrant<'_> {
    pub(super) fn commit(self, proof: super::RuntimeSourceRetirementProof) {
        self.running
            .retirement
            .set(proof)
            .expect("selected parked item has no retirement grant");
    }
}

impl PrivateExecutionAdmission {
    /// Authenticate an unchecked parked return without selecting a checked item.
    pub(super) fn validate_unchecked_return(
        &self,
        session: &PersistentSession,
        scope: ScopeId,
    ) -> Result<(), SessionError> {
        if !Arc::ptr_eq(&self.owner, session.admission_owner())
            || self.owner_epoch != session.admission_owner().epoch()
            || !session.has_lib()
            || self.session != session.lib().session_id()
            || self.library != session.lib().compile_view_identity
            || scope != self.private_scope
        {
            return Err(super::SessionTransitionReason::OwnerChanged.into());
        }
        let state = self.state.lock();
        if state.phase != PrivateExecutionPhase::Open
            || self.frozen_intent().is_some()
            || !matches!(state.authored, PrivateAuthoredProgram::Ready(_))
        {
            return Err(super::SessionTransitionReason::WrongPhase.into());
        }
        session.validate_lexical_scope_lease(scope, &self.scope_lease)?;
        RuntimeOriginalSource::with_sources_and_targets(
            [self.original_source()?],
            [self.scope_lease.clone()],
            |sources, _| {
                super::RuntimeSourceAdmission::with_open_admissions(
                    sources.iter().map(|source| source.source_admission()),
                    || (),
                )
            },
        )?;
        Ok(())
    }

    /// Select the exact active item; a nested callback hole is not its owner.
    pub fn capture_checked_return_owner(
        self: &Arc<Self>,
        session: &PersistentSession,
    ) -> Result<RuntimeCheckedReturnOwner, SessionError> {
        let prefix = match &self.state.lock().authored {
            PrivateAuthoredProgram::Active { prefix, .. } => prefix.upgrade(),
            _ => None,
        }
        .ok_or(super::SessionTransitionReason::WrongPhase)?;
        let state = prefix.state.lock();
        let private_state = self.state.lock();
        prefix.started.checkpoint()?;
        let CellPhase::Parked(running) = &state.phase else {
            return Err(super::SessionTransitionReason::WrongPhase.into());
        };
        let original = self.original_source()?;
        let selected = RuntimeCheckedReturnOwner {
            prefix: Arc::downgrade(&prefix),
            execution: Arc::downgrade(self),
            running: Arc::downgrade(running),
            original: original.source_admission().clone(),
            admission_digest: prefix.admission.digest(),
        };
        if !prefix.admission.belongs_to(session)
            || !selected.matches_active(&prefix, self, running, &state, &private_state)
        {
            return Err(super::SessionTransitionReason::OwnerChanged.into());
        }
        session.validate_lexical_scope_lease(self.private_scope(), &self.scope_lease)?;
        if !state.snapshot().is_current_predecessor_locked(
            &prefix.admission,
            session,
            self.private_scope(),
            Some(&private_state),
        ) {
            return Err(super::SessionTransitionReason::PublicBaselineChanged.into());
        }
        state
            .snapshot()
            .scoped_inputs
            .validate_item(session, running.execution.item())?;
        prefix.admission.with_open_sources(|| ())?;
        Ok(selected)
    }
}

pub(crate) enum CheckedCaptureSettlement {
    Committed,
    Discarded(Vec<DiscardedPrivateBinding>),
}

/// Travels with the existing resident continuation token. It records no
/// completed prefix while an effect is parked or an execution has failed.
#[derive(Debug)]
pub(crate) struct CheckedTurnCompletion {
    prefix: Arc<RuntimeCheckedPrefix>,
    running: Arc<RunningCheckedItem>,
}

/// Prospective terminal lineage. Native retirement must succeed before its
/// exact checked owner may install this frontier.
pub(crate) struct PreparedTerminalPrefix {
    prefix: Arc<RuntimeCheckedPrefix>,
    running: Arc<RunningCheckedItem>,
    frontier: Arc<PrivateSettledFrontier>,
}

static_assertions::assert_not_impl_any!(PreparedTerminalPrefix: Clone, Copy);

/// Effective ancestry relative to the checked root item. A green descendant
/// remains green when it enters a synchronous resource scope.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChildBorrowKind {
    SynchronousScope,
    GreenThread,
}

/// Retains exact item identity without acquiring its completion obligation.
/// Only a captured child callback and its invocation retain this borrow.
#[derive(Clone, Debug)]
pub(crate) struct CheckedItemBorrow {
    prefix: std::sync::Weak<RuntimeCheckedPrefix>,
    running: Arc<RunningCheckedItem>,
    item_index: usize,
    kind: ChildBorrowKind,
}

impl CheckedItemBorrow {
    #[cfg(test)]
    pub(crate) fn wait_at_completion_admission(&self) {
        let Some(prefix) = self.prefix.upgrade() else {
            return;
        };
        let gate = prefix.child_completion_gate.lock().take();
        if let Some(gate) = gate {
            gate.reached
                .send(())
                .expect("completion admission observer retained");
            gate.released
                .recv()
                .expect("completion admission observer releases child");
        }
    }

    pub(crate) fn descendant(&self, requested: ChildBorrowKind) -> Self {
        let mut child = self.clone();
        if requested == ChildBorrowKind::GreenThread {
            child.kind = ChildBorrowKind::GreenThread;
        }
        child
    }

    pub(crate) fn validate(&self, session: &PersistentSession) -> Result<(), SessionError> {
        let prefix = self
            .prefix
            .upgrade()
            .ok_or(super::SessionTransitionReason::OwnerChanged)?;
        let state = prefix.state.lock();
        let private = prefix.admission.private_execution();
        let private_state = private.map(|private| private.state.lock());
        prefix.started.checkpoint()?;
        if !prefix.admission.belongs_to(session) {
            return Err(super::SessionTransitionReason::OwnerChanged.into());
        }
        let scope = prefix.admission.scope;
        session.validate_lexical_scope_lease(scope, &prefix.admission._retained_scope)?;
        if private_state
            .as_ref()
            .is_some_and(|state| state.phase != PrivateExecutionPhase::Open)
        {
            return Err(SessionError::StaleStagedDeclaration);
        }
        if private_state.as_ref().is_some_and(|private| match &private.authored {
            PrivateAuthoredProgram::Active { prefix: active, admission_digest, .. } => {
                !std::sync::Weak::ptr_eq(active, &self.prefix)
                    || *admission_digest != prefix.admission.digest()
            }
            PrivateAuthoredProgram::Ready(frontier) => {
                !matches!(&state.phase, CellPhase::Complete(snapshot) if frontier.matches_world(snapshot.world()))
            }
            _ => true,
        }) {
            return Err(super::SessionTransitionReason::OwnerChanged.into());
        }
        if self.running.execution.item().index() != self.item_index {
            return Err(super::SessionTransitionReason::OwnerChanged.into());
        }
        if !state.snapshot().is_current_predecessor_locked(
            &prefix.admission,
            session,
            scope,
            private_state.as_deref(),
        ) {
            return Err(super::SessionTransitionReason::PublicBaselineChanged.into());
        }
        state
            .snapshot()
            .scoped_inputs
            .validate_item(session, self.running.execution.item())?;
        let exact_parked = matches!(&state.phase, CellPhase::Parked(current) if Arc::ptr_eq(current, &self.running));
        let proof = self.running.retirement.get();
        if let Some(proof) = proof {
            if !exact_parked
                || proof.checked_return().is_none_or(|selected| {
                    !std::sync::Weak::ptr_eq(&selected.prefix, &self.prefix)
                        || !std::sync::Weak::ptr_eq(
                            &selected.running,
                            &Arc::downgrade(&self.running),
                        )
                        || selected.admission_digest != prefix.admission.digest()
                })
            {
                return Err(super::SessionTransitionReason::OwnerChanged.into());
            }
        } else {
            let allowed = exact_parked
                || self.kind == ChildBorrowKind::GreenThread
                    && match &state.phase {
                        CellPhase::Running(current) => Arc::ptr_eq(current, &self.running),
                        CellPhase::Ready(snapshot) | CellPhase::Complete(snapshot) => {
                            snapshot.compiler_prefix.next_item() == self.item_index + 1
                        }
                        _ => false,
                    };
            if !allowed {
                return Err(super::SessionTransitionReason::WrongPhase.into());
            }
        }
        let original = prefix.admission.original_source()?;
        RuntimeOriginalSource::with_sources_and_targets(
            [original.clone()],
            [prefix.admission._retained_scope.clone()],
            |sources, _| match proof {
                Some(proof) => proof.with_current(original.source_admission(), || ()),
                None => super::RuntimeSourceAdmission::with_open_admissions(
                    sources.iter().map(|source| source.source_admission()),
                    || (),
                ),
            },
        )?;
        Ok(())
    }
}

/// The active invocation owns failure settlement until it transfers the
/// obligation to a captured result or the actual parked continuation.
pub(crate) struct RunningCheckedTicket {
    completion: Option<Arc<CheckedTurnCompletion>>,
}

impl RunningCheckedTicket {
    pub(crate) fn new(completion: Arc<CheckedTurnCompletion>) -> Self {
        Self {
            completion: Some(completion),
        }
    }

    pub(crate) fn completion(&self) -> &Arc<CheckedTurnCompletion> {
        self.completion.as_ref().expect("an active running ticket")
    }

    pub(crate) fn handoff(mut self) {
        self.completion.take();
    }
}

impl Drop for RunningCheckedTicket {
    fn drop(&mut self) {
        if let Some(completion) = &self.completion {
            completion.fail();
        }
    }
}

static_assertions::assert_not_impl_any!(RunningCheckedTicket: Clone, Copy);

/// The exact running operation transfers its one capture obligation. Dropping
/// an unsettled capture cannot make a successful private frontier.
pub(crate) struct CheckedCaptureTicket {
    prefix: Arc<RuntimeCheckedPrefix>,
    running: Arc<RunningCheckedItem>,
    settled: bool,
}

static_assertions::assert_not_impl_any!(CheckedCaptureTicket: Clone, Copy);

impl CheckedCaptureTicket {
    pub(crate) fn execution(&self) -> &Arc<tidepool_toolchain::checked_cell::ExactCompiledItem> {
        &self.running.execution
    }

    pub(crate) fn scope(&self) -> ScopeId {
        self.prefix.admission.scope
    }

    pub(crate) fn settle(
        mut self,
        session: &mut PersistentSession,
        captured: super::resident::CapturedCheckedValueSet,
    ) -> Result<CheckedCaptureSettlement, SessionError> {
        let completion = CheckedTurnCompletion {
            prefix: Arc::clone(&self.prefix),
            running: Arc::clone(&self.running),
        };
        let outcome = completion.settle_captured(session, &self, captured)?;
        self.settled = true;
        Ok(outcome)
    }
}

impl Drop for CheckedCaptureTicket {
    fn drop(&mut self) {
        if self.settled {
            return;
        }
        let mut state = self.prefix.state.lock();
        if matches!(&state.phase, CellPhase::Capturing(running) if Arc::ptr_eq(running, &self.running))
        {
            state.phase = CellPhase::Failed(state.snapshot().clone());
            if let Some(private) = self.prefix.admission.private_execution() {
                private.fail_authored_program(self.prefix.admission.digest());
            }
        }
    }
}

impl CheckedTurnCompletion {
    pub(crate) fn terminal_position(&self) -> (usize, usize) {
        let item = self.running.execution.item().index();
        (item, self.prefix.program.items().len() - item - 1)
    }

    fn with_terminal_state<T>(
        &self,
        session: &PersistentSession,
        private: &Arc<PrivateExecutionAdmission>,
        operation: impl FnOnce(
            &mut RuntimeCheckedState,
            &mut PrivateExecutionState,
        ) -> Result<T, SessionError>,
    ) -> Result<T, SessionError> {
        let selected = RuntimeCheckedReturnOwner {
            prefix: Arc::downgrade(&self.prefix),
            execution: Arc::downgrade(private),
            running: Arc::downgrade(&self.running),
            original: private.original_source()?.source_admission().clone(),
            admission_digest: self.prefix.admission.digest(),
        };
        let mut state = self.prefix.state.lock();
        let mut lifecycle = private.state.lock();
        self.prefix.started.checkpoint()?;
        if !self.prefix.admission.belongs_to(session)
            || !selected.matches_active(&self.prefix, private, &self.running, &state, &lifecycle)
        {
            return Err(super::SessionTransitionReason::OwnerChanged.into());
        }
        session.validate_lexical_scope_lease(private.private_scope(), &private.scope_lease)?;
        if !state.snapshot().is_current_predecessor_locked(
            &self.prefix.admission,
            session,
            private.private_scope(),
            Some(&lifecycle),
        ) {
            return Err(super::SessionTransitionReason::PublicBaselineChanged.into());
        }
        state
            .snapshot()
            .scoped_inputs
            .validate_item(session, self.running.execution.item())?;
        self.prefix
            .admission
            .with_open_sources(|| operation(&mut state, &mut lifecycle))?
    }

    pub(crate) fn prepare_terminal_prefix(
        &self,
        session: &PersistentSession,
        private: &Arc<PrivateExecutionAdmission>,
    ) -> Result<PreparedTerminalPrefix, SessionError> {
        self.with_terminal_state(session, private, |state, lifecycle| {
            let frontier = PrivateExecutionAdmission::active_terminal(
                lifecycle,
                self.prefix.admission.digest(),
            )?
            .complete_terminal_prefix(
                &self.prefix.program,
                &self.running.execution,
                state.snapshot().world(),
            )?;
            Ok(PreparedTerminalPrefix {
                prefix: self.prefix.clone(),
                running: self.running.clone(),
                frontier,
            })
        })
    }

    pub(crate) fn commit_terminal_prefix(
        &self,
        session: &PersistentSession,
        private: &Arc<PrivateExecutionAdmission>,
        prepared: PreparedTerminalPrefix,
    ) -> Result<(), SessionError> {
        if !Arc::ptr_eq(&prepared.prefix, &self.prefix)
            || !Arc::ptr_eq(&prepared.running, &self.running)
        {
            return Err(super::SessionTransitionReason::OwnerChanged.into());
        }
        let prior = self.with_terminal_state(session, private, |state, lifecycle| {
            if !prepared.frontier.matches_world(state.snapshot().world()) {
                return Err(SessionError::WorldCellPublicationBaseStale);
            }
            state.phase = CellPhase::TerminalPrefix(state.snapshot().clone());
            Ok(std::mem::replace(
                &mut lifecycle.authored,
                PrivateAuthoredProgram::Ready(prepared.frontier),
            ))
        })?;
        drop(prior);
        Ok(())
    }

    pub(crate) fn child_borrow(&self, kind: ChildBorrowKind) -> CheckedItemBorrow {
        CheckedItemBorrow {
            prefix: Arc::downgrade(&self.prefix),
            running: Arc::clone(&self.running),
            item_index: self.running.execution.item().index(),
            kind,
        }
    }

    pub(crate) fn capture_ticket(&self) -> Result<CheckedCaptureTicket, SessionError> {
        let mut state = self.prefix.state.lock();
        if !matches!(&state.phase, CellPhase::Running(running) if Arc::ptr_eq(running, &self.running))
        {
            return Err(super::SessionTransitionReason::WrongPhase.into());
        }
        state.phase = CellPhase::Capturing(Arc::clone(&self.running));
        Ok(CheckedCaptureTicket {
            prefix: Arc::clone(&self.prefix),
            running: Arc::clone(&self.running),
            settled: false,
        })
    }

    pub(crate) fn validate_capture_ticket(
        &self,
        ticket: &CheckedCaptureTicket,
    ) -> Result<(), SessionError> {
        if !Arc::ptr_eq(&self.prefix, &ticket.prefix)
            || !Arc::ptr_eq(&self.running, &ticket.running)
            || !matches!(&self.prefix.state.lock().phase, CellPhase::Capturing(running) if Arc::ptr_eq(running, &self.running))
        {
            return Err(super::SessionTransitionReason::WrongPhase.into());
        }
        Ok(())
    }

    pub(crate) fn park(&self, scope: ScopeId) -> Result<(), SessionError> {
        if scope != self.prefix.admission.scope {
            return Err(super::SessionTransitionReason::ScopeRevoked.into());
        }
        let mut state = self.prefix.state.lock();
        if !matches!(&state.phase, CellPhase::Running(running) if Arc::ptr_eq(running, &self.running))
        {
            return Err(super::SessionTransitionReason::WrongPhase.into());
        }
        state.phase = CellPhase::Parked(Arc::clone(&self.running));
        Ok(())
    }

    pub(crate) fn begin_reentry(
        &self,
        session: &PersistentSession,
        scope: ScopeId,
    ) -> Result<(), SessionError> {
        // Schedule only before acquiring owner locks. The phase change below
        // remains inside the same source-gated admission as its validation.
        #[cfg(test)]
        self.prefix.wait_at_reentry_admission();
        let mut state = self.prefix.state.lock();
        let private = self.prefix.admission.private_execution();
        let private_state = private.map(|private| private.state.lock());
        self.prefix.started.checkpoint()?;
        if !self.prefix.admission.belongs_to(session) {
            return Err(super::SessionTransitionReason::OwnerChanged.into());
        }
        if self.prefix.admission.scope != scope {
            return Err(super::SessionTransitionReason::ScopeRevoked.into());
        }
        session.validate_lexical_scope_lease(scope, &self.prefix.admission._retained_scope)?;
        if private_state
            .as_ref()
            .is_some_and(|state| state.phase != PrivateExecutionPhase::Open)
        {
            return Err(SessionError::StaleStagedDeclaration);
        }
        if !matches!(&state.phase, CellPhase::Parked(running) if Arc::ptr_eq(running, &self.running))
        {
            return Err(super::SessionTransitionReason::WrongPhase.into());
        }
        if !state.snapshot().is_current_predecessor_locked(
            &self.prefix.admission,
            session,
            scope,
            private_state.as_deref(),
        ) {
            return Err(super::SessionTransitionReason::PublicBaselineChanged.into());
        }
        state
            .snapshot()
            .scoped_inputs
            .validate_item(session, self.running.execution.item())?;
        let original = self.prefix.admission.original_source()?;
        let proof = self.running.retirement.get();
        if proof.is_some_and(|proof| {
            proof.checked_return().is_none_or(|selected| {
                !std::sync::Weak::ptr_eq(&selected.prefix, &Arc::downgrade(&self.prefix))
                    || !std::sync::Weak::ptr_eq(&selected.running, &Arc::downgrade(&self.running))
                    || selected.admission_digest != self.prefix.admission.digest()
            })
        }) {
            return Err(super::SessionTransitionReason::OwnerChanged.into());
        }
        RuntimeOriginalSource::with_sources_and_targets(
            [original.clone()],
            [self.prefix.admission._retained_scope.clone()],
            |sources, _| {
                let commit = || state.phase = CellPhase::Running(Arc::clone(&self.running));
                match proof {
                    Some(proof) => proof.with_current(original.source_admission(), commit),
                    None => super::RuntimeSourceAdmission::with_open_admissions(
                        sources.iter().map(|source| source.source_admission()),
                        commit,
                    ),
                }
            },
        )?;
        Ok(())
    }

    pub(crate) fn rejected_reentry(&self) {
        let mut state = self.prefix.state.lock();
        if matches!(&state.phase, CellPhase::Running(running) if Arc::ptr_eq(running, &self.running))
        {
            state.phase = CellPhase::Parked(Arc::clone(&self.running));
        }
    }

    pub(crate) fn fail(&self) {
        let mut state = self.prefix.state.lock();
        if matches!(&state.phase, CellPhase::Running(running) | CellPhase::Parked(running) if Arc::ptr_eq(running, &self.running))
        {
            state.phase = CellPhase::Failed(state.snapshot().clone());
            if let Some(private) = self.prefix.admission.private_execution() {
                private.fail_authored_program(self.prefix.admission.digest());
            }
        }
    }

    /// Native installation changes runtime selection and custody, not the
    /// compiler prefix from which this exact item was prepared. Keep its
    /// association current before evaluation can suspend on a compiler query.
    pub(crate) fn install_native_turn_in(
        &self,
        session: &mut PersistentSession,
        scope: ScopeId,
        metadata: &tidepool_repr::DataConTable,
        resolved: super::persistent::ResolvedNativeTurn,
    ) -> Result<super::persistent::InstalledCertifiedTurn, super::resident::ResidentError> {
        self.install_native_in(session, scope, |session| {
            session.install_native_turn_in(scope, metadata, resolved)
        })
    }

    pub(crate) fn install_closed_turn_in(
        &self,
        session: &mut PersistentSession,
        scope: ScopeId,
        metadata: &tidepool_repr::DataConTable,
        plan: &super::prepared::ClosedInstantiationPlan,
    ) -> Result<super::persistent::InstalledCertifiedTurn, super::resident::ResidentError> {
        self.install_native_in(session, scope, |session| {
            session.install_closed_turn_in(
                scope,
                metadata,
                plan,
                self.prefix.captured_source_origin(),
            )
        })
    }

    fn install_native_in(
        &self,
        session: &mut PersistentSession,
        scope: ScopeId,
        install: impl FnOnce(
            &mut PersistentSession,
        ) -> Result<
            super::persistent::InstalledCertifiedTurn,
            super::prepared::PreparedRuntimeError,
        >,
    ) -> Result<super::persistent::InstalledCertifiedTurn, super::resident::ResidentError> {
        if let Some(private) = self.prefix.admission.private_execution() {
            private.ensure_open()?;
        }
        let association = {
            let state = self.prefix.state.lock();
            if !self.prefix.admission.belongs_to(session)
                || self.prefix.admission.scope != scope
                || state
                    .running()
                    .map(|ticket| &ticket.execution)
                    .is_none_or(|execution| !Arc::ptr_eq(execution, &self.running.execution))
                || !state
                    .snapshot()
                    .is_current_predecessor(&self.prefix.admission, session, scope)
            {
                return Err(SessionError::StaleStagedDeclaration.into());
            }
            let predecessor = state.snapshot().world();
            {
                let association = session
                    .lib()
                    .tips
                    .get(&scope)
                    .and_then(|tip| tip.inspection_world.live())
                    .ok_or(SessionError::MissingPublishedCompilerWorld(scope))?;
                let source = self.prefix.admission.world_source_reference()?;
                let original = self.prefix.admission.original_source()?;
                if !Arc::ptr_eq(&association.world, predecessor)
                    || !session.inspection_world_base_is_current(
                        &association.base,
                        source,
                        &original,
                    )
                {
                    return Err(SessionError::StaleStagedDeclaration.into());
                }
                association.clone()
            }
        };
        // This owner earns and retains the actual source transaction claims.
        // They permit finishing an admitted installation across a later fence;
        // an outer gate lock here would recursively lock the same admissions.
        let installed = install(session)?;
        Ok(installed.associate_checked(session, &association))
    }

    pub(crate) fn validates_private_overlay(
        &self,
        session: &PersistentSession,
        scope: ScopeId,
        binders: &[&super::BoundBinder],
    ) -> Result<bool, SessionError> {
        let Some(private) = self.prefix.admission.private_execution() else {
            return Ok(false);
        };
        if !self.prefix.admission.belongs_to(session)
            || private.private_scope != scope
            || self.prefix.admission.scope != scope
            || self
                .prefix
                .state
                .lock()
                .running()
                .map(|ticket| &ticket.execution)
                .is_none_or(|execution| !Arc::ptr_eq(execution, &self.running.execution))
        {
            return Err(SessionError::StaleStagedDeclaration);
        }
        self.running.execution.validate_bound_binders(
            &binders
                .iter()
                .map(|binder| super::turn::encode_bound_binder_authority(binder))
                .collect::<Vec<_>>(),
        )?;
        Ok(true)
    }

    fn settle_captured(
        &self,
        session: &mut PersistentSession,
        ticket: &CheckedCaptureTicket,
        captured: super::resident::CapturedCheckedValueSet,
    ) -> Result<CheckedCaptureSettlement, SessionError> {
        self.validate_capture_ticket(ticket)?;
        if let Some(private) = self.prefix.admission.private_execution() {
            private.ensure_open()?;
        }
        session.validate_lexical_scope_lease(
            self.prefix.admission.scope,
            &self.prefix.admission._retained_scope,
        )?;
        {
            self.prefix
                .admission
                .original_source()?
                .validate_source_issuer()?;
        }
        let mut state = self.prefix.state.lock();
        if !self.prefix.admission.belongs_to(session)
            || !matches!(&state.phase, CellPhase::Capturing(running) if Arc::ptr_eq(running, &self.running))
        {
            return Err(SessionError::StaleStagedDeclaration);
        }
        {
            let private = self
                .prefix
                .admission
                .private_execution()
                .ok_or(SessionError::StaleStagedDeclaration)?;
            if private.private_scope() != self.prefix.admission.scope
                || self.running.execution.item().index()
                    != state.snapshot().compiler_prefix.next_item()
            {
                return Err(SessionError::StaleStagedDeclaration);
            }
        }
        if let Some(proof) = self.running.retirement.get() {
            let private = self
                .prefix
                .admission
                .private_execution()
                .ok_or(SessionError::StaleStagedDeclaration)?;
            let mut lifecycle = private.state.lock();
            let PrivateAuthoredProgram::Active {
                admission_digest, ..
            } = &lifecycle.authored
            else {
                return Err(super::SessionTransitionReason::WrongPhase.into());
            };
            if *admission_digest != self.prefix.admission.digest() {
                return Err(SessionError::StaleStagedDeclaration);
            }
            let bindings = captured
                .values()
                .iter()
                .map(|value| DiscardedPrivateBinding {
                    id: value.id(),
                    name: value.name().to_owned(),
                })
                .collect::<Vec<_>>();
            let completion =
                if self.running.execution.item().index() + 1 == self.prefix.program.items().len() {
                    ReturnedProgramCompletion::Complete
                } else {
                    ReturnedProgramCompletion::UnrunTrailingItems
                };
            proof.validate_current(self.prefix.admission.original_source()?.source_admission())?;
            // Completion of this native return is not a completed compiler frontier.
            // The staged values retain their custody until dropped below; none are installed.
            state.phase = CellPhase::ReturnedAfterRetirement(state.snapshot().clone());
            lifecycle.authored = PrivateAuthoredProgram::ReturnedAfterRetirement {
                completion,
                bindings: bindings.clone(),
            };
            drop(captured);
            return Ok(CheckedCaptureSettlement::Discarded(bindings));
        }
        let compiler_prefix = state
            .snapshot()
            .compiler_prefix
            .append(self.running.execution.clone())?;
        let completed_values = self.prefix.admission.private_execution().map(|private| {
            let values = captured
                .values()
                .iter()
                .map(|value| {
                    (
                        value.id(),
                        CertifiedPrivateValueWrite {
                            name: value.name().to_owned(),
                            identity: value.identity().clone(),
                            generation: value.generation(),
                            root_id: value.handle().raw().0,
                            proof: CertifiedPrivateValueProof::Execution(
                                self.running.execution.clone(),
                            ),
                            visible_host: None,
                        },
                    )
                })
                .collect::<Vec<_>>();
            (private, values)
        });
        let successor = {
            let predecessor = state.snapshot().world();
            let mut bindings = Vec::with_capacity(captured.values().len());
            for value in captured.values() {
                let row = captured
                    .row()
                    .ok_or(super::SessionTransitionReason::PreparedValueChanged)?;
                bindings.push(
                    tidepool_toolchain::compiler_world::CompilerWorldBinding::from_checked_value(
                        value.name(),
                        value.identity(),
                        value.id(),
                        self.prefix.admission.scope.0,
                        row.clone(),
                    ),
                );
            }
            self.prefix.program.item_successor(
                predecessor,
                self.running.execution.item(),
                bindings,
            )?
        };
        let predecessor_world = *state.snapshot().world().logical_id();
        let bound_binding_ids = captured
            .values()
            .iter()
            .map(|value| value.id().raw())
            .collect::<Vec<_>>();
        let private = self.prefix.admission.private_execution();
        let mut lifecycle = private.map(|private| private.state.lock());
        let progress = lifecycle
            .as_ref()
            .map(|state| state.after_item(&self.prefix, compiler_prefix.next_item(), &successor))
            .transpose()?;
        let prepared = prepare_checked_snapshot(
            session,
            &state,
            &self.prefix.admission,
            compiler_prefix,
            Some(&captured),
            successor,
        )?;
        let captured = captured.prepare_commit(session, ticket)?;
        self.prefix
            .admission
            .with_open_sources(|| -> Result<(), SessionError> {
                if !self.prefix.admission.belongs_to(session) {
                    return Err(super::SessionTransitionReason::OwnerChanged.into());
                }
                captured.commit(session);
                prepared.commit(
                    session,
                    &mut state,
                    &self.prefix.admission,
                    &self.prefix.program,
                );
                if let Some((state, progress)) = lifecycle.as_mut().zip(progress) {
                    state.authored = progress;
                }
                if let Some((private, values)) = completed_values {
                    private.completed_values.lock().extend(values);
                }
                Ok(())
            })??;
        {
            let output = self.prefix.program.world_program();
            let successor = state.snapshot().world();
            tracing::debug!(target: "exomonad_harness::timing",
                base_logical_world = ?output.logical().logical_id(),
                predecessor_world = ?predecessor_world,
                successor_world = ?successor.logical_id(),
                output_certificate = ?output.certificate_sha256(),
                item_ordinal = self.running.execution.item().index(),
                bound_binding_ids = ?bound_binding_ids,
                "checked World item successor installed");
        }

        Ok(CheckedCaptureSettlement::Committed)
    }
}

struct PreparedCheckedSnapshot {
    scope: ScopeId,
    compiler_prefix: tidepool_toolchain::checked_cell::ExactCompiledPrefix,
    interfaces: CheckedInterfaces,
    added_interface: Option<(u64, [u8; 32])>,
    scoped_inputs: ScopedResolvedInputs,
    successor: tidepool_toolchain::compiler_world::CheckedWorldSuccessor,
    original_source: Arc<RuntimeOriginalSource>,
    source: Arc<super::GenerationArtifactReference>,
    target: Arc<RuntimeLexicalScopeLease>,
}

fn prepare_checked_snapshot(
    session: &mut PersistentSession,
    state: &RuntimeCheckedState,
    admission: &RuntimeCellAdmission,
    compiler_prefix: tidepool_toolchain::checked_cell::ExactCompiledPrefix,
    captured: Option<&super::resident::CapturedCheckedValueSet>,
    successor: tidepool_toolchain::compiler_world::CheckedWorldSuccessor,
) -> Result<PreparedCheckedSnapshot, SessionError> {
    let scope = admission.scope;
    session
        .public_visibility_snapshot_in(scope)
        .ok_or(SessionError::DeadScope(scope))?;
    let mut interfaces = state.snapshot().interfaces.clone();
    let mut added_interface = None;
    if let Some(interface) = captured.and_then(|values| values.row()) {
        let module = interface.owner();
        let digest = interfaces.interface_digest(interface.bytes_owned());
        match state.interface_index.get(&module.gen.0) {
            Some(existing) if existing != &digest => {
                return Err(SessionError::StaleStagedDeclaration)
            }
            Some(_) => {}
            None => {
                interfaces = interfaces.append(
                    AdmittedValueInterface::from_checked(interface.clone()),
                    digest,
                );
                added_interface = Some((module.gen.0, digest));
            }
        }
    }
    let prior = &state.snapshot().scoped_inputs;
    let scoped_inputs = match captured {
        Some(values) => prior.with_captured(Arc::clone(&admission._retained_scope), values)?,
        None => prior.clone(),
    };
    session
        .compile_view_key_in(scope)
        .ok_or(SessionError::DeadScope(scope))?;
    if session
        .lib()
        .tips
        .get(&scope)
        .and_then(|tip| tip.inspection_world.live())
        .is_none_or(|association| !Arc::ptr_eq(&association.world, state.snapshot().world()))
    {
        return Err(SessionError::StaleStagedDeclaration);
    }
    Ok(PreparedCheckedSnapshot {
        scope,
        compiler_prefix,
        interfaces,
        added_interface,
        scoped_inputs,
        successor,
        original_source: admission.original_source()?,
        source: admission.world_source_reference()?.clone(),
        target: admission._retained_scope.clone(),
    })
}

impl PreparedCheckedSnapshot {
    fn commit(
        self,
        session: &mut PersistentSession,
        state: &mut RuntimeCheckedState,
        admission: &RuntimeCellAdmission,
        program: &tidepool_toolchain::checked_cell::CellProgram,
    ) {
        let scope = self.scope;
        // Only the preflighted value insertions changed this exclusively held
        // session. Source choices, lexical liveness and compiler inputs are
        // unchanged; their witnesses were checked before publication.
        let visibility = session
            .public_visibility_snapshot_in(scope)
            .expect("prepared capture visibility");
        let successor = self.successor;
        let original_source = self.original_source;
        let source = self.source;
        let target = self.target;
        let snapshot = {
            let key = session
                .compile_view_key_in(scope)
                .expect("prepared capture compiler witness");
            let association = Arc::new(super::inspection::InspectionWorldAssociation {
                base: super::inspection::InspectionWorldBase {
                    scope,
                    key: key.clone(),
                    binding_snapshot: visibility.source_selection.clone(),
                    owner: session.admission_owner().clone(),
                    epoch: session.admission_owner().epoch(),
                    source,
                    original_source: super::inspection::InspectionWorldSourceObservation::new(
                        &original_source,
                    ),
                    target: super::inspection::InspectionWorldLeaseObservation::new(&target),
                },
                world: successor.world().clone(),
            });
            let tip = session
                .lib_mut()
                .tips
                .get_mut(&scope)
                .expect("prepared capture scope");
            tip.inspection_world.install(association);
            Arc::new(world_checked_snapshot(
                successor.world().clone(),
                key,
                state.snapshot().session_root.clone(),
                visibility,
                self.interfaces,
                self.compiler_prefix,
                admission.digest(),
                self.scoped_inputs,
            ))
        };
        if let Some((generation, digest)) = self.added_interface {
            state.interface_index.insert(generation, digest);
        }
        state.commit(snapshot, program);
    }
}

fn world_checked_snapshot(
    world: Arc<tidepool_toolchain::compiler_world::CompilerWorld>,
    key: super::persistent::CompileViewKey,
    session_root: PathBuf,
    visibility: PublicVisibilitySnapshot,
    interfaces: CheckedInterfaces,
    compiler_prefix: tidepool_toolchain::checked_cell::ExactCompiledPrefix,
    admission: [u8; 32],
    scoped_inputs: ScopedResolvedInputs,
) -> RuntimeCheckedPrefixSnapshot {
    let mut digest = blake3::Hasher::new();
    let mut frame = |bytes: &[u8]| {
        digest.update(&(bytes.len() as u64).to_le_bytes());
        digest.update(bytes);
    };
    frame(b"TidepoolRuntimeCheckedPrefix2");
    frame(&admission);
    frame(&(compiler_prefix.next_item() as u64).to_le_bytes());
    frame(b"world");
    frame(world.logical_id());
    frame(&visibility.epoch.to_le_bytes());
    frame(&visibility.declaration_tip.0.to_le_bytes());
    match visibility.machine_incarnation {
        Some(incarnation) => {
            frame(&[1]);
            frame(&incarnation.0.to_le_bytes());
        }
        None => frame(&[0]),
    }
    for (name, id) in &visibility.bindings {
        frame(b"binding");
        frame(name.as_bytes());
        frame(&id.raw().to_le_bytes());
    }
    frame(b"interfaces");
    frame(&interfaces.commitment);
    frame(b"actual-native-imports");
    frame(&scoped_inputs.commitment);
    for key in visibility.source_instances.iter() {
        frame(b"native");
        frame(&key.instance.raw().to_le_bytes());
        frame(&key.value.0.to_le_bytes());
    }
    RuntimeCheckedPrefixSnapshot {
        session_root,
        world,
        key,
        visibility,
        interfaces,
        scoped_inputs,
        compiler_prefix,
        digest: *digest.finalize().as_bytes(),
    }
}

impl AdmittedValueInterface {
    fn from_checked(
        checked_artifact: Arc<tidepool_toolchain::checked_cell::CheckedValueArtifact>,
    ) -> Self {
        Self {
            snapshot: ValueInterfaceSnapshot {
                module: checked_artifact.owner(),
                bytes: checked_artifact.bytes_owned().clone(),
            },
            checked_artifact,
        }
    }
    pub fn checked_artifact(&self) -> &Arc<tidepool_toolchain::checked_cell::CheckedValueArtifact> {
        &self.checked_artifact
    }
    pub fn module(&self) -> tidepool_repr::SessionModule {
        self.snapshot.module
    }
    pub fn bytes(&self) -> &[u8] {
        &self.snapshot.bytes
    }
    pub fn bytes_owned(&self) -> &Arc<[u8]> {
        &self.snapshot.bytes
    }
}

impl std::fmt::Debug for RuntimeCellAdmission {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RuntimeCellAdmission")
            .field("session", &self.session)
            .field("scope", &self.scope)
            .field("reserved_generations", &self.reserved_generations)
            .field("digest", &self.digest)
            .field("world_reservation", &self.compiler_basis.reservation)
            .field(
                "private_declaration_tip",
                &self.compiler_basis.association.base.key.generation(),
            )
            .finish_non_exhaustive()
    }
}

impl RuntimeCellAdmission {
    fn with_open_sources<T>(
        &self,
        action: impl FnOnce() -> T,
    ) -> Result<T, super::SourceAdmissionError> {
        RuntimeOriginalSource::with_sources_and_targets(
            [self.compiler_basis.original_source.clone()],
            [self._retained_scope.clone()],
            |sources, _| {
                super::RuntimeSourceAdmission::with_open_admissions(
                    sources.iter().map(|source| source.source_admission()),
                    action,
                )
            },
        )
    }

    pub(super) fn world_source_reference(
        &self,
    ) -> Result<&Arc<super::GenerationArtifactReference>, SessionError> {
        Ok(&self.compiler_basis.source)
    }

    /// The source owner captured for this compiler preparation. World requests
    /// retain their original source independently of the target placement lease.
    pub(super) fn compiler_preparation_source(&self) -> Arc<RuntimeOriginalSource> {
        self.compiler_basis.original_source.clone()
    }

    pub(super) fn original_source(&self) -> Result<Arc<RuntimeOriginalSource>, SessionError> {
        Ok(self.compiler_basis.original_source.clone())
    }

    pub(super) fn admit_compiler_preparation(
        &self,
        source: &super::RuntimeSourceCompilerTransaction,
    ) -> Result<(), super::SourceAdmissionError> {
        source.admit_original(
            &self.compiler_basis.original_source,
            Some(self.source_lease()),
        )
    }

    pub fn source_lease(&self) -> Arc<RuntimeLexicalScopeLease> {
        self._retained_scope.clone()
    }

    pub fn session(&self) -> super::SessionId {
        self.session
    }

    pub fn world_reservation(
        &self,
    ) -> &Arc<tidepool_toolchain::cell_plan::CompilerWorldCellReservation> {
        &self.compiler_basis.reservation
    }

    /// Issue cumulative lexical projections while the machine and prefix
    /// mutex are stowed. Only this admission's immutable checked items enter
    /// the prepared sequence consumed by declaration adoption.
    #[tracing::instrument(
        target = "exomonad_harness::timing",
        name = "cell_program.declaration_projections",
        skip_all,
        fields(inclusive = true)
    )]
    pub(super) fn prepare_declaration_projections(
        &self,
        cell: &Arc<tidepool_toolchain::checked_cell::ExactCheckedCell>,
        mut compiler_settlement: Option<&mut dyn FnMut(crate::CompilerTransactionClose)>,
    ) -> Result<(), SessionError> {
        let mut basis = None;
        let mut prepared = Vec::new();
        for index in 0..cell.item_count() {
            let item = cell.item(index)?;
            if item.admission_digest() != self.digest() {
                return Err(SessionError::StaleStagedDeclaration);
            }
            let Some(evidence) = item.planned_declaration() else {
                continue;
            };
            use tidepool_toolchain::checked_cell::CheckedPlannedCellSlot as Slot;
            let generation = match self
                .compiler_basis
                .reservation
                .items()
                .get(index)
                .map(|item| item.slot())
            {
                Some(Slot::Prologue { declaration } | Slot::Declaration { declaration }) => {
                    Generation(declaration)
                }
                _ => return Err(SessionError::StaleStagedDeclaration),
            };
            tidepool_toolchain::timing::record_host_work(
                tidepool_toolchain::timing::HostWorkCounter::DeclarationProjection,
                1,
            );
            let _join = tracing::debug_span!(target: "exomonad_harness::timing",
                "cell_program.authenticated_declaration_join", inclusive = true,
                item_ordinal = index, generation = generation.0,
                introduced_export_count = evidence.introduced_exports().len(),
            )
            .entered();
            // A value-only reservation finishes after END and cannot start a
            // compiler for an unexpected declaration in the checked output.
            let settlement = compiler_settlement
                .as_deref_mut()
                .ok_or(SessionError::StaleStagedDeclaration)?;
            // The World stage already sealed its HOME interface closure. Neither
            // family inspection nor projection needs a source search path.
            let prior = match basis.take() {
                Some(prior) => prior,
                None => self
                    .declarations
                    .basis
                    .as_ref()
                    .ok_or(SessionError::StaleStagedDeclaration)?
                    .resolve(&[], settlement)?,
            };
            let projection = super::lexical_projection::prepare_authored_projection(
                &prior,
                generation,
                evidence.clone(),
                &[],
                &[],
                &self.declarations.root,
                settlement,
            )?;
            basis = Some(projection.next_basis());
            prepared.push((item, projection));
        }
        self.declarations
            .prepared_declarations
            .set(prepared)
            .map_err(|_| SessionError::StaleStagedDeclaration)
    }

    pub(super) fn prepared_declaration(
        &self,
        item: &tidepool_toolchain::checked_cell::ExactCheckedItem,
    ) -> Result<Arc<super::lexical_projection::PreparedAuthoredDeclaration>, SessionError> {
        self.declarations
            .prepared_declarations
            .get()
            .and_then(|rows| rows.iter().find(|(prepared_item, _)| prepared_item == item))
            .map(|(_, prepared)| prepared.clone())
            .ok_or(SessionError::StaleStagedDeclaration)
    }

    pub fn private_execution(&self) -> Option<&Arc<PrivateExecutionAdmission>> {
        match &self.purpose {
            RuntimeCellPurpose::PrivateExecution(execution) => Some(execution),
            _ => None,
        }
    }

    pub(super) fn host_carrier(&self) -> Option<(&str, super::resident::HostBindingType)> {
        match &self.purpose {
            RuntimeCellPurpose::HostCarrier {
                binding, expected, ..
            } => Some((binding, *expected)),
            _ => None,
        }
    }
    pub(super) fn host_prototype_receipt(
        &self,
    ) -> Result<RuntimeHostPrototypeReceipt, SessionError> {
        let RuntimeCellPurpose::HostCarrier {
            authority_digest, ..
        } = &self.purpose
        else {
            return Err(SessionError::StaleStagedDeclaration);
        };
        Ok(RuntimeHostPrototypeReceipt {
            authority_digest: *authority_digest,
            issuer: Arc::downgrade(&self.owner),
            epoch: self.owner_epoch,
            session: self.session,
            _original_source: self.compiler_basis.original_source.clone(),
            _reservation: self.compiler_basis.reservation.clone(),
        })
    }

    pub fn lexical_scope(&self) -> ScopeId {
        self.scope
    }

    pub fn reserved_generations(&self) -> &[Generation] {
        &self.reserved_generations
    }

    pub fn initial_value_generation(&self) -> Generation {
        self.initial_value_generation
    }

    pub fn digest(&self) -> [u8; 32] {
        self.digest.bytes()
    }
    pub(super) fn belongs_to(&self, session: &PersistentSession) -> bool {
        Arc::ptr_eq(&self.owner, session.admission_owner())
            && self.owner_epoch == session.admission_owner().epoch()
            && session.has_lib()
            && self.session == session.lib().session_id()
    }
}

impl PersistentSession {
    fn held_admission_store(
        &self,
    ) -> Result<Option<super::recovery_store::RunRecoveryStore>, SessionError> {
        self.require_lib()?.held_recovery_store()
    }

    // Tickets issued before the first native installation must name the same
    // machine lifetime that installation adopts, without allocating an engine.
    pub(super) fn reserve_admitted_machine_incarnation(
        &mut self,
        store: Option<&super::recovery_store::RunRecoveryStore>,
    ) -> Result<(), SessionError> {
        let admission = store
            .map(|store| store.begin_native_transition())
            .transpose()
            .map_err(|error| SessionError::RecoveryStore(Box::new(error)))?;
        self.ensure_machine_incarnation();
        super::complete_native_transition(admission)
    }

    pub(super) fn capture_value_interfaces(
        &self,
        view: &super::SessionCompileView,
    ) -> Result<Vec<AdmittedValueInterface>, SessionError> {
        tidepool_toolchain::timing::record_host_work(
            tidepool_toolchain::timing::HostWorkCounter::ValueInterfaceCapture,
            1,
        );
        view.reachable_values()
            .iter()
            .map(|module| {
                tidepool_toolchain::timing::record_host_work(
                    tidepool_toolchain::timing::HostWorkCounter::ReachableValueVisit,
                    1,
                );
                let artifact = self
                    .retained_checked_value_artifact(*module)
                    .ok_or(SessionError::MissingRetainedValueInterface(*module))?;
                Ok(AdmittedValueInterface::from_checked(artifact.clone()))
            })
            .collect()
    }
    fn published_host_association(
        &self,
        scope: ScopeId,
    ) -> Result<&Arc<super::inspection::InspectionWorldAssociation>, SessionError> {
        if self
            .source_lease_in(scope)?
            .private_lifecycle
            .get()
            .is_some()
        {
            return Err(SessionError::WorldCellRequiresServicePreparation);
        }
        self.require_lib()?
            .tips
            .get(&scope)
            .and_then(|state| state.inspection_world.live())
            .ok_or(SessionError::MissingPublishedCompilerWorld(scope))
    }

    pub(super) fn prepare_published_host_cell(
        &self,
        scope: ScopeId,
        residency: super::ResidentSessionResidency,
    ) -> Result<HostCellPreparation, SessionError> {
        residency.validate_for(self)?;
        let association = self.published_host_association(scope)?;
        let base = &association.base;
        let custody = base.acquire_custody(residency)?;
        if base.scope != scope
            || !self.inspection_world_base_is_current(base, &base.source, &custody.original_source)
        {
            return Err(SessionError::StaleStagedDeclaration);
        }
        Ok(HostCellPreparation {
            target: HostCellTarget::Published(association.clone()),
            custody,
        })
    }

    pub(super) fn prepare_private_host_cell(
        &self,
        preparation: Arc<PrivateHostCarrierPreparation>,
        residency: super::ResidentSessionResidency,
    ) -> Result<HostCellPreparation, SessionError> {
        residency.validate_for(self)?;
        if !matches!(
            &preparation.constructor,
            PrivateHostConstructor::Checked { .. }
        ) {
            return Err(SessionError::StaleStagedDeclaration);
        }
        self.validate_private_host_carrier(&preparation)?;
        let custody = preparation.association.base.acquire_custody(residency)?;
        Ok(HostCellPreparation {
            target: HostCellTarget::Private(preparation),
            custody,
        })
    }

    pub(super) fn prepare_private_host_carrier(
        &mut self,
        execution: Arc<PrivateExecutionAdmission>,
        authority_digest: [u8; 32],
        prototype: Option<Arc<super::resident::HostBindingPrototype>>,
    ) -> Result<Arc<PrivateHostCarrierPreparation>, SessionError> {
        if prototype.as_ref().is_some_and(|p| {
            p.authority_digest() != authority_digest || !p.receipt.belongs_to(self)
        }) {
            return Err(SessionError::StaleStagedDeclaration);
        }
        let ready = matches!(
            execution.state.lock().authored,
            PrivateAuthoredProgram::Ready(_)
        );
        let association = if ready {
            self.reconcile_private_visible_hosts(&execution, PrivateHostMountWindow::OpenExecution)?
        } else {
            self.current_private_world_association(&execution)?
        };
        let state = execution.state.lock();
        if state.phase != PrivateExecutionPhase::Open {
            return Err(SessionError::StaleStagedDeclaration);
        }
        let mode = match &state.authored {
            PrivateAuthoredProgram::Ready(frontier)
                if frontier.matches_world(&association.world) =>
            {
                PrivateCarrierMode::Ready(frontier.clone())
            }
            PrivateAuthoredProgram::Active {
                admission_digest,
                predecessor,
                ..
            } if Arc::ptr_eq(predecessor, &association.world) => PrivateCarrierMode::Active {
                admission_digest: *admission_digest,
            },
            _ => return Err(SessionError::WorldCellPublicationIncomplete),
        };
        drop(state);
        // Only this occurrence's prototype contributes TYPE owners. Its
        // request-local projection never advances the authored SOURCE basis.
        let constructor = match prototype {
            Some(prototype) => {
                let types = association
                    .world
                    .prepare_host_types(std::slice::from_ref(prototype.compiler()))?;
                PrivateHostConstructor::Retained { prototype, types }
            }
            None => PrivateHostConstructor::Checked { authority_digest },
        };
        Ok(Arc::new(PrivateHostCarrierPreparation {
            execution,
            association,
            constructor,
            mode,
        }))
    }

    fn validate_private_host_carrier(
        &self,
        preparation: &PrivateHostCarrierPreparation,
    ) -> Result<(), SessionError> {
        let current = self.current_private_world_association(&preparation.execution)?;
        if preparation.association.base.scope != preparation.execution.private_scope()
            || !self.inspection_world_base_is_current(
                &preparation.association.base,
                &preparation.execution.compiler_basis.source,
                &preparation.execution.original_source()?,
            )
            || !preparation
                .association
                .base
                .target
                .matches(&preparation.execution.scope_lease)
        {
            return Err(SessionError::StaleStagedDeclaration);
        }
        let state = preparation.execution.state.lock();
        let same_mode = match (&preparation.mode, &state.authored) {
            (PrivateCarrierMode::Ready(captured), PrivateAuthoredProgram::Ready(current)) => {
                Arc::ptr_eq(captured, current)
            }
            (
                PrivateCarrierMode::Active {
                    admission_digest: captured,
                },
                PrivateAuthoredProgram::Active {
                    admission_digest: current,
                    predecessor,
                    ..
                },
            ) => captured == current && Arc::ptr_eq(predecessor, &preparation.association.world),
            _ => false,
        };
        if state.phase != PrivateExecutionPhase::Open
            || !same_mode
            || !Arc::ptr_eq(&current.world, &preparation.association.world)
        {
            return Err(SessionError::StaleStagedDeclaration);
        }
        Ok(())
    }

    pub(super) fn consume_host_carrier_reservation(
        &self,
        admission: &Arc<RuntimeCheckedItemAdmission>,
        execution: &Arc<tidepool_toolchain::checked_cell::ExactCompiledItem>,
        binding: &str,
        expected: super::resident::HostBindingType,
    ) -> Result<(), SessionError> {
        let store = self.held_admission_store()?;
        let prefix = admission.prefix();
        prefix.started.checkpoint()?;
        if let RuntimeCellPurpose::HostCarrier {
            private_preparation: Some(preparation),
            ..
        } = &prefix.admission.purpose
        {
            self.validate_private_host_carrier(preparation)?;
        }
        let mut state = prefix.state.lock();
        let scope = prefix.admission.scope;
        if prefix.admission.host_carrier() != Some((binding, expected))
            || !prefix.admission.belongs_to(self)
            || !Arc::ptr_eq(state.snapshot(), admission.snapshot())
            || state.running().is_some()
            || state.reservation().is_none_or(|reservation| {
                reservation.item != *execution.item()
                    || reservation.placement != *execution.placement()
                    || reservation.digest != admission.digest()
            })
            || prefix.program.items().len() != 1
            || prefix.program.items()[0]
                .native()
                .is_none_or(|original| !Arc::ptr_eq(original, execution))
            || !state
                .snapshot()
                .is_current_predecessor(&prefix.admission, self, scope)
        {
            return Err(SessionError::StaleStagedDeclaration);
        }
        execution.validate_runtime_admission(prefix.admission.digest())?;
        state
            .snapshot()
            .scoped_inputs
            .validate_item(self, execution.item())?;
        execution.validate_required_native_imports(state.snapshot().actual_retained_imports())?;
        execution.validate_settled_native_bindings(state.snapshot().settled_native_bindings())?;
        let admission = store
            .as_ref()
            .map(|store| store.begin_native_transition())
            .transpose()
            .map_err(|error| SessionError::RecoveryStore(Box::new(error)))?;
        // Mounting a host payload never executes or completes the placeholder.
        state.phase = CellPhase::HostConstructorConsumed(state.snapshot().clone());
        super::complete_native_transition(admission)?;
        Ok(())
    }

    /// Check exhaustion before the authoritative owner manifest rename.
    pub(crate) fn prepare_execution_admission_epoch_advance(&self) -> Result<u64, SessionError> {
        self.admission_owner()
            .epoch()
            .checked_add(1)
            .ok_or_else(|| SessionError::RecoveryManifest {
                path: self.lib().root.clone(),
                detail: "execution admission epoch exhausted".into(),
            })
    }

    /// Successful durable owner transfer fences every offer and publication
    /// issued before that transfer, while their scopes remain alive for abort.
    /// The next epoch was preflighted under this same exclusive checkout.
    #[cfg(test)]
    pub(crate) fn invalidate_execution_admissions_after_owner_transfer(&mut self, next: u64) {
        self.admission_owner()
            .with_source_transition(|transition| transition.advance_epoch(next));
    }

    pub fn admit_checked_item(
        &mut self,
        prefix: Arc<RuntimeCheckedPrefix>,
        item: tidepool_toolchain::checked_cell::ExactCheckedItem,
    ) -> Result<Arc<RuntimeCheckedItemAdmission>, SessionError> {
        self.reserve_checked_item_start(prefix, item)
            .map(ReservedCheckedItemStart::into_admission)
    }

    pub(super) fn reserve_checked_item_start(
        &mut self,
        prefix: Arc<RuntimeCheckedPrefix>,
        item: tidepool_toolchain::checked_cell::ExactCheckedItem,
    ) -> Result<ReservedCheckedItemStart, SessionError> {
        prefix.started.checkpoint()?;
        let scope = prefix.admission.scope;
        self.validate_lexical_scope_lease(scope, &prefix.admission._retained_scope)?;
        {
            prefix
                .admission
                .original_source()?
                .validate_source_issuer()?;
        }
        let store = self.held_admission_store()?;
        // Declare the owner before the locks so unwind releases both locks
        // before exact reservation failure settlement can inspect them.
        let start;
        let mut state = prefix.state.lock();
        let mut private_state = prefix
            .admission
            .private_execution()
            .map(|private| private.state.lock());
        if !prefix.admission.belongs_to(self)
            || !item.same_cell(&prefix.first_item)
            || {
                prefix
                    .program
                    .items()
                    .get(item.index())
                    .is_none_or(|prepared| prepared.checked_item() != &item)
            }
            || item.index() != state.snapshot().compiler_prefix.next_item()
            || state.running().is_some()
            || !state.is_ready()
            || !state.snapshot().is_current_predecessor_locked(
                &prefix.admission,
                self,
                scope,
                private_state.as_deref(),
            )
        {
            return Err(SessionError::StaleStagedDeclaration);
        }
        let snapshot = state.snapshot().clone();
        use tidepool_toolchain::checked_cell::{
            CheckedItemKind as CheckedKind, CheckedPlannedCellSlot as Slot,
        };
        let slot = prefix
            .admission
            .world_reservation()
            .items()
            .get(item.index())
            .ok_or(SessionError::StaleStagedDeclaration)?
            .slot();
        match (&slot, item.kind()) {
            (Slot::Prologue { .. } | Slot::Declaration { .. }, CheckedKind::Declaration)
            | (Slot::Bind { .. }, CheckedKind::Bind)
            | (Slot::Expression, CheckedKind::Expression) => {}
            _ => return Err(SessionError::StaleStagedDeclaration),
        };
        let mut digest = blake3::Hasher::new();
        digest.update(b"TidepoolRuntimeCheckedItem2");
        digest.update(&snapshot.digest());
        digest.update(&(item.index() as u64).to_le_bytes());
        match &slot {
            Slot::Prologue { declaration } | Slot::Declaration { declaration } => {
                digest.update(b"declaration");
                digest.update(&declaration.to_le_bytes());
            }
            Slot::Bind { value } => {
                digest.update(b"binding");
                digest.update(&value.to_le_bytes());
            }
            Slot::Expression => {
                digest.update(b"expression");
            }
        }
        let digest = *digest.finalize().as_bytes();
        let reservation = Arc::new(CheckedItemReservation {
            snapshot,
            item,
            placement: slot,
            digest,
        });
        let prepared = Arc::new(RuntimeCheckedItemAdmission {
            prefix: prefix.clone(),
            ticket: Arc::clone(&reservation),
        });
        start = ReservedCheckedItemStart {
            admission: Some(prepared),
        };
        let admission = store
            .as_ref()
            .map(|store| store.begin_native_transition())
            .transpose()
            .map_err(|error| SessionError::RecoveryStore(Box::new(error)))?;
        prefix.admission.with_open_sources(|| {
            if !state.snapshot().is_current_predecessor_locked(
                &prefix.admission,
                self,
                scope,
                private_state.as_deref(),
            ) {
                return Err(SessionError::StaleStagedDeclaration);
            }
            if let Some(execution) = prefix.admission.private_execution() {
                let preparation = prefix
                    .admission
                    .compiler_basis
                    .preparation
                    .as_ref()
                    .ok_or(SessionError::StaleStagedDeclaration)?;
                execution.claim_authored_program(
                    &prefix,
                    preparation,
                    private_state
                        .as_deref_mut()
                        .expect("private admission guard"),
                )?;
            }
            state.phase = CellPhase::Reserved(reservation);
            Ok(())
        })??;
        drop(private_state);
        drop(state);
        super::complete_native_transition(admission)?;
        Ok(start)
    }

    pub(super) fn adopt_checked_pure_discard(
        &mut self,
        admission: &RuntimeCheckedItemAdmission,
    ) -> Result<(), SessionError> {
        self.reap_admission_leases();
        let prefix = &admission.prefix;
        let owner = &prefix.admission;
        let private = owner
            .private_execution()
            .ok_or(SessionError::StaleStagedDeclaration)?;
        let mut state = prefix.state.lock();
        let mut lifecycle = private.state.lock();
        prefix.started.checkpoint()?;
        if !owner.belongs_to(self)
            || private.private_scope() != owner.scope
            || state
                .reservation()
                .is_none_or(|ticket| !Arc::ptr_eq(ticket, &admission.ticket))
            || !matches!(
                admission.placement(),
                tidepool_toolchain::checked_cell::CheckedPlannedCellSlot::Expression
            )
        {
            return Err(SessionError::StaleStagedDeclaration);
        }
        let prior = admission.snapshot();
        let item = admission.item();
        owner.original_source()?.validate_source_issuer()?;
        prior.scoped_inputs.validate_item(self, item)?;
        let compiler_prefix = prior.compiler_prefix.append_pure_discard(item.clone())?;
        let successor = prefix.program.item_successor(prior.world(), item, [])?;
        let progress = lifecycle.after_item(prefix, compiler_prefix.next_item(), &successor)?;
        let prepared =
            prepare_checked_snapshot(self, &state, owner, compiler_prefix, None, successor)?;
        owner.with_open_sources(|| {
            prefix.started.checkpoint()?;
            if !prior.is_current_predecessor_locked(owner, self, owner.scope, Some(&lifecycle)) {
                return Err(SessionError::StaleStagedDeclaration);
            }
            prepared.commit(self, &mut state, owner, &prefix.program);
            lifecycle.authored = progress;
            Ok(())
        })?
    }

    /// Adopt the compiler-owned original declaration from this same checked
    /// offer. Its reserved identity and bytes are never rendered or recompiled.
    pub fn adopt_checked_declaration(
        &mut self,
        admission: Arc<RuntimeCheckedItemAdmission>,
    ) -> Result<super::DeclarationPlaneCommit, SessionError> {
        let mut timing = tidepool_toolchain::timing::InvocationTiming::start_summary(
            "runtime.declaration_adoption",
            "validate_item",
        );
        let result = (|| {
            // A lease dropped off checkout revokes its scope at the next entry,
            // before any declaration can commit against that scope's old view.
            self.reap_admission_leases();
            let prefix = &admission.prefix;
            prefix.started.checkpoint()?;
            let mut state = prefix.state.lock();
            let scope = prefix.admission.scope;
            let item = admission.item();
            if !prefix.admission.belongs_to(self)
                || !Arc::ptr_eq(state.snapshot(), admission.snapshot())
                || state.running().is_some()
                || state.reservation().is_none_or(|reserved| {
                    reserved.item != *item || reserved.placement != *admission.placement()
                })
                || !state
                    .snapshot()
                    .is_current_predecessor(&prefix.admission, self, scope)
            {
                return Err(SessionError::StaleStagedDeclaration);
            }
            let certificate = item
                .planned_declaration()
                .ok_or(SessionError::StaleStagedDeclaration)?;
            let original_source = item
                .planned_declaration_source()
                .ok_or(SessionError::StaleStagedDeclaration)?;
            use tidepool_toolchain::checked_cell::CheckedPlannedCellSlot as Slot;
            let generation = match prefix
                .admission
                .world_reservation()
                .items()
                .get(item.index())
                .map(|item| item.slot())
            {
                Some(Slot::Prologue { declaration } | Slot::Declaration { declaration }) => {
                    Generation(declaration)
                }
                _ => return Err(SessionError::StaleStagedDeclaration),
            };
            let prepared = prefix.admission.prepared_declaration(item)?;
            let module = tidepool_repr::SessionModule::lib(generation);
            if prepared.generation != generation
                || prepared.parent != self.lib().scope_tip(scope)
                || !prepared.evidence.same_selected_acquisitions(certificate)
                || certificate.product().owner().unit != "main"
                || certificate.product().owner().module != module.module_name()
                || !self.lib().log.is_reserved(generation)
            {
                return Err(SessionError::StaleStagedDeclaration);
            }
            // Decode only the immutable observations owned by this exact item.
            // Caller-editable CellCheck fields never supply adoption authority.
            timing.advance("decode_observation");
            let checked = super::turn::decode_cell_out(item.cell_observations(), "", 0, "")?;
            let observation = checked
                .items
                .get(item.index())
                .ok_or(SessionError::StaleStagedDeclaration)?;
            if observation.verdict.kind != super::TurnKind::Decl
                || observation.source != item.source()
            {
                return Err(SessionError::StaleStagedDeclaration);
            }
            let receipt = super::DeclarationReceipt {
                source: super::DeclarationSource {
                    prologue: checked.prologue,
                    body: observation.source.clone(),
                },
                binders: observation.verdict.binders.clone(),
                items: observation.verdict.items.clone(),
            };
            timing.advance("stage_declaration");
            let external_imports = self.lib().workbench_imports_in(scope);
            let visible_values = self.declaration_values_in(scope);
            let base_tip = self.lib().scope_tip(scope);
            let turn = super::render::DeclTurn {
                normalized: receipt.source.clone(),
                sources: vec![receipt.source.replay_source(&external_imports)],
                external_imports,
                workbench_imports: receipt.source.prologue.workbench_imports(),
                items: receipt.items.clone(),
                value_types: std::collections::BTreeMap::new(),
                retracts: Vec::new(),
                parent: (base_tip.0 > 0).then_some(base_tip),
            };
            let staged = super::StagedDeclaration {
                generation,
                reserved: true,
                persistence: if prefix
                    .admission
                    .private_execution()
                    .is_some_and(|private| private.durable_owner.is_some())
                {
                    super::DeclarationPersistence::Durable
                } else {
                    super::DeclarationPersistence::Ephemeral
                },
                module,
                receipt,
                exact_context: self.lib().current_exact_context_in(scope),
                session_id: self.lib().id,
                root: self.lib().root.clone(),
                scope,
                base_generation: generation,
                base_tip,
                turn,
                visible_values,
                rendered: super::render::RenderedModule {
                    module,
                    source: original_source.to_owned(),
                    body_line: 0,
                    hoisted_lines: false,
                },
                certified_authored: Some(prepared.clone()),
            };
            timing.advance("extend_compiler_prefix");
            let compiler_prefix = state
                .snapshot()
                .compiler_prefix
                .append_declaration_with_projection(
                    item.clone(),
                    prepared.projection.composition(),
                )?;
            timing.advance("validate_predecessor");
            let mut lifecycle = prefix
                .admission
                .private_execution()
                .map(|private| private.state.lock());
            let commit = {
                let predecessor = state.snapshot().world().clone();
                let source = prefix.admission.world_source_reference()?.clone();
                let original_source = prefix.admission.original_source()?;
                original_source.validate_source_issuer()?;
                let authored_source =
                    super::resident::AuthoredNativeSource::from_checked_declaration(&admission)?;
                let target = prefix.admission._retained_scope.clone();
                self.validate_lexical_scope_lease(scope, &target)?;
                if self
                    .lib()
                    .tips
                    .get(&scope)
                    .and_then(|tip| tip.inspection_world.live())
                    .is_none_or(|association| !Arc::ptr_eq(&association.world, &predecessor))
                {
                    return Err(SessionError::StaleStagedDeclaration);
                }
                let mut imports = self.lib().workbench_imports_in(scope);
                imports.extend(&staged.turn.workbench_imports);
                let import_lines = imports.source_lines();
                let prior = state.snapshot().clone();
                let interfaces = prior.interfaces.clone();
                let scoped_inputs = prior.scoped_inputs.clone();
                let owner = self.admission_owner().clone();
                let epoch = owner.epoch();
                // Direct stage observations are checked independently. Lifetime
                // roots come from the accepted join's full native body closure.
                let selected = item.world_selected_runtime_inputs();
                prior.scoped_inputs.validate_item(self, item)?;
                for input in selected.inputs() {
                    let entry = self
                        .bindings()
                        .get(input.session_var())
                        .filter(|entry| {
                            entry.value.identity == *input.symbol()
                                && entry.scope.0 == input.defining_scope()
                                && entry.module
                                    == tidepool_repr::SessionModule::val(Generation(
                                        input.generation(),
                                    ))
                        })
                        .ok_or(SessionError::StaleStagedDeclaration)?;
                    let handle = entry.value.handle;
                    if self
                        .prepared()
                        .and_then(|engine| engine.prepared_handle_of(handle.raw()))
                        != Some(handle)
                    {
                        return Err(SessionError::StaleStagedDeclaration);
                    }
                }
                timing.advance("prepare_and_install");
                self.adopt_staged_declaration_with_world_activation(
                staged,
                &prior.visibility,
                |key, visibility, delta| {
                    let successor = prefix.program.declaration_item_successor(
                        &predecessor,
                        item,
                        prepared.projection.composition(),
                        import_lines,
                        delta
                            .iter()
                            .map(|(name, binding)| (name.as_str(), binding.as_ref().map(|binding| {
                                tidepool_toolchain::compiler_world::CompilerWorldBinding::from_checked_value(
                                    name, &binding.identity, binding.id, binding.defining_scope, binding.row.clone(),
                                )
                            }))),
                    )?;
                    let progress = lifecycle.as_ref()
                        .map(|state| state.after_item(prefix, compiler_prefix.next_item(), &successor))
                        .transpose()?;
                    let association = Arc::new(super::inspection::InspectionWorldAssociation {
                        base: super::inspection::InspectionWorldBase {
                            scope,
                            key: key.clone(),
                            binding_snapshot: visibility.source_selection.clone(),
                            owner,
                            epoch,
                            source,
                            original_source:
                                super::inspection::InspectionWorldSourceObservation::new(
                                    &original_source,
                                ),
                            target: super::inspection::InspectionWorldLeaseObservation::new(
                                &target,
                            ),
                        },
                        world: Arc::clone(successor.world()),
                    });
                    let next = Arc::new(world_checked_snapshot(
                        Arc::clone(successor.world()),
                        key,
                        prior.session_root.clone(),
                        visibility,
                        interfaces,
                        compiler_prefix,
                        prefix.admission.digest(),
                        scoped_inputs,
                    ));
                    Ok(move |lib: &mut super::SessionLib| {
                        let tip = lib.tips.get_mut(&scope).expect("prepared declaration scope");
                        tip.native_sources.insert(authored_source);
                        tip.inspection_world.install(association);
                        state.commit(next, &prefix.program);
                        if let Some((state, progress)) = lifecycle.as_mut().zip(progress) {
                            state.authored = progress;
                        }
                    })
                },
            )?
            };
            Ok(commit)
        })();
        timing.finish(result.is_ok());
        result
    }

    pub fn retain_lexical_scope(
        &mut self,
        source: ScopeId,
    ) -> Result<Arc<RuntimeLexicalScopeLease>, SessionError> {
        self.reap_admission_leases();
        self.retain_current_lexical_scope(source)
    }

    /// Retain the current operation's scope without processing off-checkout
    /// retirements in the middle of a commit and its snapshot settlement.
    fn retain_current_lexical_scope(
        &mut self,
        source: ScopeId,
    ) -> Result<Arc<RuntimeLexicalScopeLease>, SessionError> {
        let scope = self
            .mint_detached_scope(source)
            .ok_or(SessionError::DeadScope(source))?;
        self.prepared_lexical_scope_lease(scope)
    }

    pub(super) fn mint_unpublished_notebook_scope(
        &mut self,
        prerequisite: Option<Arc<RuntimeLexicalScopeLease>>,
    ) -> Result<UnpublishedNotebookScope, SessionError> {
        if self.source_transaction.is_some() {
            return Err(super::SourceAdmissionError::ForeignTransaction.into());
        }
        let lease = self.mint_notebook_scope_with_lease(prerequisite)?;
        Ok(UnpublishedNotebookScope { lease: Some(lease) })
    }

    pub(super) fn prepared_lexical_scope_lease(
        &self,
        scope: ScopeId,
    ) -> Result<Arc<RuntimeLexicalScopeLease>, SessionError> {
        self.prepared_lexical_scope_lease_with_source(scope, None)
    }

    pub(super) fn prepared_lexical_scope_lease_with_source(
        &self,
        scope: ScopeId,
        prerequisite: Option<Arc<RuntimeLexicalScopeLease>>,
    ) -> Result<Arc<RuntimeLexicalScopeLease>, SessionError> {
        if !self.scope_tree().is_live(scope) {
            return Err(SessionError::DeadScope(scope));
        }
        if let Some(prerequisite) = &prerequisite {
            prerequisite.validate_lexical_issuer()?;
        }
        let mut leases = self.admission_owner().lexical_leases.lock();
        if let Some(existing) = leases.get(&scope).and_then(|record| record.lease.as_ref()) {
            let lease = existing.upgrade().ok_or(SessionError::DeadScope(scope))?;
            if lease.owner_epoch != self.admission_owner().epoch() {
                return Err(SessionError::WrongPublicManifestTicket);
            }
            drop(leases);
            lease.validate_lexical_issuer()?;
            return Ok(lease);
        }
        let owns_source_admission = leases
            .get(&scope)
            .is_none_or(|record| record.owns_source_admission);
        let prerequisites = match leases.get(&scope) {
            Some(record) => record
                .prerequisites
                .iter()
                .map(|lease| {
                    lease
                        .upgrade()
                        .ok_or(super::SourceAdmissionError::StaleSourceLease)
                })
                .collect::<Result<Vec<_>, _>>()?,
            None => prerequisite.into_iter().collect(),
        };
        let source_admission = leases
            .get(&scope)
            .map(|record| record.source_admission.clone())
            .unwrap_or_else(|| {
                super::RuntimeSourceAdmission::new(
                    scope,
                    prerequisites
                        .first()
                        .map(|lease| lease.source_admission().clone()),
                )
            });
        let mut source_prerequisites = match leases.get(&scope) {
            Some(record) => record
                .source_prerequisites
                .iter()
                .map(|source| {
                    source
                        .upgrade()
                        .ok_or(super::SourceAdmissionError::StaleSourceLease)
                })
                .collect::<Result<Vec<_>, _>>()?,
            None => prerequisites
                .iter()
                .map(|lease| lease.original_source.clone())
                .collect(),
        };
        if let Some(transaction) = &self.source_transaction {
            if !source_prerequisites
                .iter()
                .any(|source| Arc::ptr_eq(source, &transaction.source))
            {
                source_prerequisites.push(transaction.source.clone());
            }
        }
        let owner_epoch = self.admission_owner().epoch();
        let original_source = match leases
            .get(&scope)
            .and_then(|record| record.original_source.as_ref())
        {
            Some(source) => source
                .upgrade()
                .ok_or(super::SourceAdmissionError::StaleSourceLease)?,
            None => Arc::new(RuntimeOriginalSource {
                owner: self.admission_owner().clone(),
                owner_epoch,
                scope,
                source_admission: source_admission.clone(),
                prerequisites: source_prerequisites,
            }),
        };
        let lease = Arc::new(RuntimeLexicalScopeLease {
            owner: self.admission_owner().clone(),
            owner_epoch,
            scope,
            original_source,
            source_admission: source_admission.clone(),
            prerequisites,
            private_lifecycle: OnceLock::new(),
        });
        leases.insert(
            scope,
            RuntimeLexicalScopeRecord {
                owner_epoch,
                lexical_live: true,
                lease: Some(Arc::downgrade(&lease)),
                original_source: Some(Arc::downgrade(&lease.original_source)),
                owns_source_admission,
                prerequisites: lease.prerequisites.iter().map(Arc::downgrade).collect(),
                source_prerequisites: lease
                    .original_source
                    .prerequisites
                    .iter()
                    .map(Arc::downgrade)
                    .collect(),
                source_admission,
            },
        );
        drop(leases);
        lease.validate_lexical_issuer()?;
        Ok(lease)
    }

    pub(super) fn source_lease_in(
        &self,
        scope: ScopeId,
    ) -> Result<Arc<RuntimeLexicalScopeLease>, super::SourceAdmissionError> {
        if !self.scope_tree().is_live(scope) {
            return Err(super::SourceAdmissionError::MissingTargetLease { scope });
        }
        self.admission_owner()
            .lexical_leases
            .lock()
            .get(&scope)
            .and_then(|record| record.lease.as_ref())
            .and_then(std::sync::Weak::upgrade)
            .ok_or(super::SourceAdmissionError::MissingTargetLease { scope })
    }

    pub(super) fn prepared_notebook_scope_lease(
        &mut self,
        scope: ScopeId,
        prerequisite: Option<Arc<RuntimeLexicalScopeLease>>,
    ) -> Result<Arc<RuntimeLexicalScopeLease>, SessionError> {
        if let Some(prerequisite) = &prerequisite {
            prerequisite.validate_lexical_issuer()?;
        }
        // An unleased captured scope has custody provenance, but has not yet
        // selected its own executable world. Only initial notebook adoption
        // replaces that inherited admission with the actual issuer's gate.
        let inherited = {
            let scopes = self.admission_owner().lexical_leases.lock();
            scopes
                .get(&scope)
                .filter(|record| record.lease.is_none())
                .map(|record| {
                    if record.owner_epoch != self.admission_owner().epoch() || !record.lexical_live
                    {
                        return Err(super::SourceAdmissionError::StaleSourceLease);
                    }
                    let lexical = record
                        .prerequisites
                        .iter()
                        .map(|lease| {
                            lease
                                .upgrade()
                                .ok_or(super::SourceAdmissionError::StaleSourceLease)
                        })
                        .collect::<Result<Vec<_>, _>>()?;
                    let sources = record
                        .source_prerequisites
                        .iter()
                        .map(|source| {
                            source
                                .upgrade()
                                .ok_or(super::SourceAdmissionError::StaleSourceLease)
                        })
                        .collect::<Result<Vec<_>, _>>()?;
                    Ok((
                        record.owner_epoch,
                        record.source_admission.clone(),
                        lexical,
                        sources,
                    ))
                })
                .transpose()?
        };
        let independent_source = if let Some((epoch, gate, lexical, sources)) = inherited {
            // Authenticate the saved unleased record before replacing its source
            // owner. Adoption must never refresh stale custody to the live epoch.
            RuntimeOriginalSource::with_sources_and_targets(
                sources,
                lexical,
                |sources, leases| {
                    super::RuntimeSourceAdmission::with_open_admissions(
                        sources
                            .iter()
                            .map(|source| source.source_admission())
                            .chain(leases.iter().map(|lease| lease.source_admission()))
                            .chain(std::iter::once(&gate)),
                        || {
                            let mut scopes = self.admission_owner().lexical_leases.lock();
                            let current = scopes.get(&scope).is_some_and(|record| {
                                record.owner_epoch == epoch
                                    && epoch == self.admission_owner().epoch()
                                    && record.lexical_live
                                    && record.lease.is_none()
                                    && record.source_admission.same_owner(&gate)
                            });
                            if !current || !self.scope_tree().is_live(scope) {
                                return Err(super::SourceAdmissionError::StaleSourceLease);
                            }
                            scopes.remove(&scope);
                            Ok(())
                        },
                    )
                },
            )??;
            true
        } else {
            !self
                .admission_owner()
                .lexical_leases
                .lock()
                .contains_key(&scope)
        };
        let lease = self.prepared_lexical_scope_lease_with_source(scope, prerequisite.clone())?;
        let expected = prerequisite.into_iter().collect::<Vec<_>>();
        if lease.prerequisites.len() != expected.len()
            || !lease
                .prerequisites
                .iter()
                .zip(expected.iter())
                .all(|(a, b)| Arc::ptr_eq(a, b))
        {
            return Err(super::SourceAdmissionError::StaleSourceLease.into());
        }
        if independent_source {
            self.clear_independent_source_observation(scope);
        }
        Ok(lease)
    }

    pub(super) fn inherit_source_admission(&self, source: ScopeId, target: ScopeId) {
        let inherited = {
            let records = self.admission_owner().lexical_leases.lock();
            records.get(&source).map(|record| {
                let prerequisites = match &record.lease {
                    Some(lease) => vec![lease.clone()],
                    None => record.prerequisites.clone(),
                };
                (
                    record.source_admission.clone(),
                    prerequisites,
                    match &record.original_source {
                        Some(source) => vec![source.clone()],
                        None => record.source_prerequisites.clone(),
                    },
                )
            })
        }
        .or_else(|| {
            self.source_transaction.as_ref().map(|owner| {
                (
                    owner.source.source_admission().clone(),
                    Vec::new(),
                    vec![Arc::downgrade(&owner.source)],
                )
            })
        });
        if let Some((source_admission, prerequisites, source_prerequisites)) = inherited {
            self.admission_owner().lexical_leases.lock().insert(
                target,
                RuntimeLexicalScopeRecord {
                    owner_epoch: self.admission_owner().epoch(),
                    lexical_live: true,
                    lease: None,
                    original_source: None,
                    owns_source_admission: false,
                    source_admission,
                    prerequisites,
                    source_prerequisites,
                },
            );
        }
    }

    pub(super) fn retire_source_admission(&self, scope: ScopeId) {
        let record = self.admission_owner().lexical_leases.lock().remove(&scope);
        if let Some(record) = record {
            if record.owns_source_admission {
                record.source_admission.retire_scope(scope);
            }
        }
        // Drop leases outside the custody lock: lease Drop queues retirement.
        let released = {
            let mut held = self.uncertain_source_scopes.lock();
            let mut released = Vec::new();
            let mut index = 0;
            while index < held.targets.len() {
                if held.targets[index].scope == scope {
                    released.push(held.targets.swap_remove(index));
                } else {
                    index += 1;
                }
            }
            let mut original_released = Vec::new();
            let mut index = 0;
            while index < held.originals.len() {
                if held.originals[index].scope == scope {
                    original_released.push(held.originals.swap_remove(index));
                } else {
                    index += 1;
                }
            }
            (released, original_released)
        };
        drop(released);
    }

    pub(super) fn release_unheld_original_source_record(&self, scope: ScopeId) {
        let released = {
            let mut records = self.admission_owner().lexical_leases.lock();
            let unheld = records.get(&scope).is_some_and(|record| {
                record
                    .lease
                    .as_ref()
                    .is_none_or(|lease| lease.upgrade().is_none())
                    && record
                        .original_source
                        .as_ref()
                        .is_none_or(|source| source.upgrade().is_none())
            });
            unheld.then(|| records.remove(&scope)).flatten()
        };
        if let Some(record) = released {
            if record.owns_source_admission {
                record.source_admission.retire_scope(scope);
            }
        }
    }

    pub(super) fn invalidate_lexical_scope_custody(&self, scope: ScopeId) {
        if let Some(record) = self.admission_owner().lexical_leases.lock().get_mut(&scope) {
            record.lexical_live = false;
        }
    }
    /// Validate a retained placement without minting another scope or changing
    /// its custody. Owner transfer invalidates an unconsumed placement grant.
    pub fn validate_lexical_scope_lease(
        &self,
        scope: ScopeId,
        lease: &RuntimeLexicalScopeLease,
    ) -> Result<(), SessionError> {
        if !Arc::ptr_eq(&lease.owner, self.admission_owner())
            || lease.owner_epoch != self.admission_owner().epoch()
            || lease.scope != scope
        {
            return Err(SessionError::StaleStagedDeclaration);
        }
        if !self.scope_tree().is_live(scope) {
            return Err(SessionError::DeadScope(scope));
        }
        lease.validate_lexical_issuer()?;
        Ok(())
    }
    fn checkpoint_snapshot_source(
        &self,
        parent: ScopeId,
        epoch: u64,
    ) -> Result<CheckpointSnapshotSource, SessionError> {
        if self.source_transaction.is_some() {
            return Err(super::SourceAdmissionError::ForeignTransaction.into());
        }
        let records = self.admission_owner().lexical_leases.lock();
        let Some(record) = records.get(&parent) else {
            return Ok(CheckpointSnapshotSource {
                parent: None,
                parent_source: None,
                gate: None,
                lexical: Vec::new(),
                sources: Vec::new(),
            });
        };
        if record.owner_epoch != epoch || !record.lexical_live {
            return Err(super::SourceAdmissionError::StaleSourceLease.into());
        }
        let stale = || super::SourceAdmissionError::StaleSourceLease;
        let parent = record
            .lease
            .as_ref()
            .map(|lease| lease.upgrade().ok_or_else(stale))
            .transpose()?;
        let parent_source = record
            .original_source
            .as_ref()
            .map(|source| source.upgrade().ok_or_else(stale))
            .transpose()?;
        let lexical = record
            .prerequisites
            .iter()
            .map(|lease| lease.upgrade().ok_or_else(stale))
            .collect::<Result<Vec<_>, _>>()?;
        let sources = match &parent_source {
            Some(source) => source.prerequisites.clone(),
            None => record
                .source_prerequisites
                .iter()
                .map(|source| source.upgrade().ok_or_else(stale))
                .collect::<Result<Vec<_>, _>>()?,
        };
        Ok(CheckpointSnapshotSource {
            parent,
            parent_source,
            gate: Some(record.source_admission.clone()),
            lexical,
            sources,
        })
    }

    fn clear_independent_source_observation(&mut self, scope: ScopeId) {
        // A copied association observes the old original-source/canonical pair.
        // Independent ownership keeps facts/facades, but must establish its own
        // inspection world. Borrowing private scopes never take this path.
        if self.has_lib() {
            if let Some(state) = self.lib_mut().tips.get_mut(&scope) {
                state.inspection_world.evict();
            }
        }
    }

    fn prepare_checkpoint_capsule(
        &mut self,
        scope: ScopeId,
        epoch: u64,
        source: &CheckpointSnapshotSource,
    ) -> Result<Arc<RuntimeLexicalScopeLease>, SessionError> {
        source.validate()?;
        {
            let mut records = self.admission_owner().lexical_leases.lock();
            if records
                .get(&scope)
                .is_some_and(|record| record.lease.is_some())
            {
                return Err(super::SourceAdmissionError::StaleSourceLease.into());
            }
            records.insert(
                scope,
                RuntimeLexicalScopeRecord {
                    owner_epoch: epoch,
                    lexical_live: true,
                    lease: None,
                    original_source: None,
                    owns_source_admission: true,
                    prerequisites: source.lexical.iter().map(Arc::downgrade).collect(),
                    source_prerequisites: source.sources.iter().map(Arc::downgrade).collect(),
                    source_admission: super::RuntimeSourceAdmission::new(
                        scope,
                        source
                            .lexical
                            .first()
                            .map(|lease| lease.source_admission().clone()),
                    ),
                },
            );
        }
        let lease = self.prepared_lexical_scope_lease(scope)?;
        self.clear_independent_source_observation(scope);
        Ok(lease)
    }

    pub(super) fn capture_checkpoint_scope(
        &mut self,
        parent: ScopeId,
    ) -> Result<CapturedCheckpointScope, SessionError> {
        let owner = self.admission_owner().clone();
        let mut token_root = None;
        let mut capsule_root = None;
        let captured = (|| {
            let issuance = owner.source_issuance.read();
            let epoch = owner.epoch();
            let source = self.checkpoint_snapshot_source(parent, epoch)?;
            let scope = self
                .mint_detached_scope(parent)
                .ok_or(SessionError::DeadScope(parent))?;
            token_root = Some(scope);
            // Both roots capture the same frozen declaration/source/binding
            // environment under this checkout. Sibling topology makes capsule
            // admission independent of the disposable token root's lifetime.
            let capsule = self
                .mint_detached_scope(parent)
                .ok_or(SessionError::DeadScope(parent))?;
            capsule_root = Some(capsule);
            drop(issuance);
            // Lease preparation validates its whole prerequisite DAG and may
            // acquire this same owner's read lock. Finish that validation before
            // taking the final local issuer guard; a waiting writer must not
            // turn an ordinary second read into a recursive-lock deadlock.
            let retained_capsule = self.prepare_checkpoint_capsule(capsule, epoch, &source)?;
            // The final issuer boundary retains every original/lexical owner
            // guard through all source gates and result issuance. Never nest
            // this complete DAG validator under a separate local read guard.
            RuntimeOriginalSource::with_sources_and_targets(
                source
                    .parent_source
                    .iter()
                    .chain(source.sources.iter())
                    .cloned(),
                std::iter::once(retained_capsule.clone())
                    .chain(source.parent.iter().chain(source.lexical.iter()).cloned()),
                |sources, leases| {
                    super::RuntimeSourceAdmission::with_open_admissions(
                        sources
                            .iter()
                            .map(|source| source.source_admission())
                            .chain(leases.iter().map(|lease| lease.source_admission()))
                            .chain(source.gate.iter()),
                        || {
                            if owner.epoch() != epoch || retained_capsule.owner_epoch != epoch {
                                return Err(SessionError::StaleStagedDeclaration);
                            }
                            Ok(CapturedCheckpointScope {
                                retained_disposal: RuntimeScopeDisposal {
                                    scope,
                                    stamp: super::OwnerStamp {
                                        owner: owner.clone(),
                                        epoch,
                                    },
                                    retired: None,
                                },
                                retained_capsule,
                            })
                        },
                    )
                },
            )
            .map_err(SessionError::from)?
        })();
        if captured.is_err() {
            for scope in capsule_root.into_iter().chain(token_root) {
                self.retire_scope(scope);
            }
        }
        captured
    }

    pub(super) fn retire_checkpoint_scope(
        &mut self,
        disposal: &mut RuntimeScopeDisposal,
    ) -> Result<super::ScopeRetirement, SessionError> {
        let owner = self.admission_owner().clone();
        owner.with_source_transition(|_| {
            if !disposal.stamp.matches(&owner) || disposal.scope.is_root() {
                return Err(SessionError::StaleStagedDeclaration);
            }
            if let Some(receipt) = disposal.retired {
                return Ok(receipt);
            }
            if !self.scope_tree().is_live(disposal.scope) {
                return Err(SessionError::DeadScope(disposal.scope));
            }
            // Only this owner can construct disposal, together with a fresh
            // token root. The affine object cannot be made from an arbitrary
            // scope id or lexical lease, and has no lexical Drop behaviour.
            let receipt = self.retire_scope_exclusive(
                disposal.scope,
                ScopeSourceRetirement::RetireSourceAdmission,
            );
            disposal.retired = Some(receipt);
            Ok(receipt)
        })
    }

    pub fn mint_scope_from_lease(
        &mut self,
        lease: &RuntimeLexicalScopeLease,
    ) -> Result<ScopeId, SessionError> {
        self.reap_admission_leases();
        self.validate_lexical_scope_lease(lease.scope, lease)?;
        self.mint_detached_scope(lease.scope)
            .ok_or(SessionError::DeadScope(lease.scope))
    }

    /// Check the first child bootstrap before that child can advance its own
    /// declarations. The opaque capture authenticates its owner; the exact
    /// tip authenticates the full inherited declaration selection, including
    /// instances, family declarations and retractions.
    pub fn validate_initial_lexical_scope(
        &self,
        lease: &RuntimeLexicalScopeLease,
        target: ScopeId,
    ) -> Result<(), SessionError> {
        self.validate_lexical_scope_lease(lease.scope, lease)?;
        if !self.scope_tree().is_live(target) {
            return Err(SessionError::DeadScope(target));
        }
        let captured = self
            .compile_view_in(lease.scope)
            .ok_or(SessionError::DeadScope(lease.scope))?;
        let derived = self
            .compile_view_in(target)
            .ok_or(SessionError::DeadScope(target))?;
        if captured.library() != derived.library()
            || !match (
                captured.exact_declaration_context(),
                derived.exact_declaration_context(),
            ) {
                (Some(captured), Some(derived)) => captured.same_authenticated_context(derived),
                (None, None) => true,
                _ => false,
            }
        {
            return Err(SessionError::StaleStagedDeclaration);
        }
        Ok(())
    }

    pub fn begin_cell_program(
        &mut self,
        settled: super::SettledCellProgram,
    ) -> Result<Option<Arc<RuntimeCheckedPrefix>>, SessionError> {
        settled.checkpoint()?;
        let admission = settled.admission().clone();
        let program = settled.program().clone();
        if let Some(private) = admission.private_execution() {
            private.ensure_open()?;
        }
        self.begin_world_cell_program(admission, program, settled)
    }

    fn begin_world_cell_program(
        &mut self,
        admission: Arc<RuntimeCellAdmission>,
        program: Arc<tidepool_toolchain::checked_cell::CellProgram>,
        settled: super::SettledCellProgram,
    ) -> Result<Option<Arc<RuntimeCheckedPrefix>>, SessionError> {
        let checked = program.world_program();
        let RuntimeWorldCellInputs {
            reservation,
            preparation,
            association,
            source,
            original_source,
            ..
        } = &admission.compiler_basis;
        if let RuntimeCellPurpose::HostCarrier {
            private_preparation: Some(preparation),
            ..
        } = &admission.purpose
        {
            self.validate_private_host_carrier(preparation)?;
        }
        let execution = admission.private_execution();
        let preparation = match (execution, preparation.as_ref()) {
            (Some(execution), Some(snapshot)) if Arc::ptr_eq(&snapshot.execution, execution) => {
                snapshot.ensure_current()?;
                Some(snapshot)
            }
            (None, None) if admission.host_carrier().is_some() => None,
            _ => return Err(SessionError::StaleStagedDeclaration),
        };
        let scope = admission.scope;
        self.validate_lexical_scope_lease(scope, &admission._retained_scope)?;
        original_source.validate_source_issuer()?;
        if !admission.belongs_to(self)
            || !Arc::ptr_eq(checked.reservation(), reservation)
            || program.admission_digest() != admission.digest()
            || association.base.scope != scope
            || !self.inspection_world_base_is_current(&association.base, source, original_source)
            || !association.base.target.matches(&admission._retained_scope)
            || preparation.is_some_and(|preparation| {
                self.lib()
                    .tips
                    .get(&scope)
                    .and_then(|tip| tip.inspection_world.live())
                    .is_none_or(|association| !Arc::ptr_eq(association, preparation.association()))
            })
        {
            return Err(SessionError::StaleStagedDeclaration);
        }
        let Some(first) = program.items().first() else {
            let mut private_lifecycle = execution
                .zip(preparation)
                .map(|(execution, preparation)| (execution.state.lock(), preparation));
            admission.with_open_sources(|| {
                admission
                    .prefix_started
                    .compare_exchange(
                        false,
                        true,
                        std::sync::atomic::Ordering::AcqRel,
                        std::sync::atomic::Ordering::Acquire,
                    )
                    .map_err(|_| SessionError::StaleStagedDeclaration)?;
                if let Some((lifecycle, preparation)) = private_lifecycle.as_mut() {
                    execution_snapshot_is_ready(&lifecycle, preparation)?;
                    let frontier = preparation.frontier.complete_empty_program(&program)?;
                    lifecycle.authored = PrivateAuthoredProgram::Ready(frontier);
                }
                Ok::<(), SessionError>(())
            })??;
            return Ok(None);
        };
        let first_item = first.checked_item().clone();
        let baseline = first_item
            .baseline_checked_value_interfaces()
            .cloned()
            .map(AdmittedValueInterface::from_checked)
            .collect::<Vec<_>>();
        let (interfaces, interface_index) = CheckedInterfaces::base(&baseline);
        let scoped_inputs =
            self.bind_world_scoped_inputs(&program, Arc::clone(&admission._retained_scope))?;
        let mut visibility = self
            .public_visibility_snapshot_in(scope)
            .ok_or(SessionError::DeadScope(scope))?;
        // Keep the exact binding proof issued with the retained key. The full
        // visibility check below also checks this proof against current state.
        visibility.source_selection = association.base.binding_snapshot.clone();
        let snapshot = Arc::new(world_checked_snapshot(
            reservation.plan().world_owned().clone(),
            association.base.key.clone(),
            self.lib().root.clone(),
            visibility,
            interfaces,
            first_item.initial_prefix()?,
            admission.digest(),
            scoped_inputs.clone(),
        ));
        admission.with_open_sources(|| {
            if !snapshot.is_current(self, scope) {
                return Err(SessionError::StaleStagedDeclaration);
            }
            admission
                .prefix_started
                .compare_exchange(
                    false,
                    true,
                    std::sync::atomic::Ordering::AcqRel,
                    std::sync::atomic::Ordering::Acquire,
                )
                .map_err(|_| SessionError::StaleStagedDeclaration)?;
            Ok(())
        })??;
        let started = settled.into_started();
        Ok(Some(Arc::new(RuntimeCheckedPrefix {
            started,
            admission,
            first_item,
            program,
            state: parking_lot::Mutex::new(RuntimeCheckedState {
                phase: CellPhase::Ready(snapshot),
                interface_index,
            }),
            #[cfg(test)]
            reentry_admission_gate: parking_lot::Mutex::new(None),
            #[cfg(test)]
            child_completion_gate: parking_lot::Mutex::new(None),
        })))
    }

    /// Capsule drops happen outside checkout. The next owner entry retires
    /// their detached lease scopes through the same binding/native owner.
    pub(crate) fn reap_admission_leases(&mut self) {
        let retired = std::mem::take(&mut *self.admission_owner().retired.lock());
        for event in retired {
            let (scope, owner_epoch, lexical) = match event {
                RuntimeAdmissionRelease::Lexical { scope, owner_epoch } => {
                    (scope, owner_epoch, true)
                }
                RuntimeAdmissionRelease::OriginalSource { scope, owner_epoch } => {
                    (scope, owner_epoch, false)
                }
            };
            let current = self
                .admission_owner()
                .lexical_leases
                .lock()
                .get(&scope)
                .is_some_and(|record| {
                    record.owner_epoch == owner_epoch
                        && (!lexical
                            || record
                                .lease
                                .as_ref()
                                .is_some_and(|lease| lease.upgrade().is_none()))
                });
            if !current {
                continue;
            }
            if lexical {
                self.release_lexical_scope_resources(scope);
            }
            self.release_unheld_original_source_record(scope);
        }
    }

    fn retained_private_world_association(
        &self,
        execution: &PrivateExecutionAdmission,
    ) -> Result<Arc<super::inspection::InspectionWorldAssociation>, SessionError> {
        if !Arc::ptr_eq(&execution.owner, self.admission_owner())
            || execution.owner_epoch != self.admission_owner().epoch()
            || !self.has_lib()
            || execution.session() != self.lib().session_id()
            || execution.library != self.lib().compile_view_identity
        {
            return Err(SessionError::StaleStagedDeclaration);
        }
        let scope = execution.private_scope();
        let association = self
            .lib()
            .tips
            .get(&scope)
            .and_then(|tip| tip.inspection_world.live())
            .cloned()
            .ok_or(SessionError::MissingPublishedCompilerWorld(scope))?;
        let original_source = execution.original_source()?;
        original_source.validate_source_issuer()?;
        self.validate_lexical_scope_lease(scope, &execution.scope_lease)?;
        if association.base.scope != scope
            || !Arc::ptr_eq(&association.base.owner, self.admission_owner())
            || association.base.epoch != self.admission_owner().epoch()
            || association.base.source.sha256() != execution.compiler_basis.source.sha256()
            || !association.base.original_source.matches(&original_source)
            || !association.base.target.matches(&execution.scope_lease)
        {
            return Err(SessionError::WorldCellPublicationBaseStale);
        }
        Ok(association)
    }

    fn current_private_world_association(
        &self,
        execution: &PrivateExecutionAdmission,
    ) -> Result<Arc<super::inspection::InspectionWorldAssociation>, SessionError> {
        let association = self.retained_private_world_association(execution)?;
        if !self.inspection_world_base_is_current(
            &association.base,
            &execution.compiler_basis.source,
            &execution.original_source()?,
        ) {
            return Err(SessionError::WorldCellPublicationBaseStale);
        }
        Ok(association)
    }

    /// Settle an execution whose actual source owner has committed retirement.
    /// This is cleanup authority, never permission to publish or compile for A or B.
    pub fn settle_superseded_private_execution(
        &mut self,
        execution: &PrivateExecutionAdmission,
        proof: &super::RuntimeSourceRetirementProof,
    ) -> Result<SupersededPrivateExecution, SessionError> {
        if !Arc::ptr_eq(&execution.owner, self.admission_owner())
            || execution.owner_epoch != self.admission_owner().epoch()
            || !self.has_lib()
            || execution.session() != self.lib().session_id()
            || execution.library != self.lib().compile_view_identity
        {
            return Err(super::SessionTransitionReason::OwnerChanged.into());
        }
        // Completion takes checked-prefix exclusion before private lifecycle
        // exclusion, then issuer locks. Inspect without retaining the first guard.
        let active_prefix = match &execution.state.lock().authored {
            PrivateAuthoredProgram::Active { prefix, .. } => Some(
                prefix
                    .upgrade()
                    .ok_or(SessionError::WorldCellPublicationIncomplete)?,
            ),
            _ => None,
        };
        let mut prefix_state = active_prefix.as_ref().map(|prefix| prefix.state.lock());
        let mut state = execution.state.lock();
        if state.phase != PrivateExecutionPhase::Open || execution.frozen_intent().is_some() {
            return Err(super::SessionTransitionReason::WrongPhase.into());
        }
        if !state.pending_hosts.is_empty() {
            return Err(SessionError::WorldCellPublicationIncomplete);
        }
        // Failed installation/capture can change runtime custody without
        // advancing a successful compiler frontier. Cleanup authenticates the
        // retained source/target owners; publication still requires a current key.
        let association = self.retained_private_world_association(execution)?;
        let compiler_progress = match &state.authored {
            PrivateAuthoredProgram::Ready(frontier) => {
                if !frontier.matches_world(&association.world) {
                    return Err(SessionError::WorldCellPublicationBaseStale);
                }
                match frontier.publication() {
                    CompletedPrivateCompilerProgress::Unchanged => {
                        SupersededCompilerProgress::Unchanged
                    }
                    CompletedPrivateCompilerProgress::Checked(_) => {
                        SupersededCompilerProgress::Checked
                    }
                    CompletedPrivateCompilerProgress::TerminalPrefix(_) => {
                        SupersededCompilerProgress::TerminalPrefix
                    }
                    CompletedPrivateCompilerProgress::HostChanged(_) => {
                        SupersededCompilerProgress::HostChanged
                    }
                }
            }
            PrivateAuthoredProgram::Active {
                prefix,
                admission_digest,
                predecessor,
                ..
            } => {
                let Some(active) = active_prefix.as_ref() else {
                    return Err(SessionError::WorldCellPublicationIncomplete);
                };
                let checked = prefix_state
                    .as_ref()
                    .ok_or(SessionError::WorldCellPublicationIncomplete)?;
                if !std::sync::Weak::ptr_eq(prefix, &Arc::downgrade(active))
                    || *admission_digest != active.admission.digest()
                    || !checked.can_abort_after_source_retirement()
                {
                    return Err(SessionError::WorldCellPublicationIncomplete);
                }
                if !Arc::ptr_eq(predecessor, &association.world)
                    || !Arc::ptr_eq(checked.snapshot().world(), &association.world)
                {
                    return Err(SessionError::WorldCellPublicationBaseStale);
                }
                SupersededCompilerProgress::Incomplete
            }
            PrivateAuthoredProgram::Failed
            | PrivateAuthoredProgram::ReturnedAfterRetirement { .. } => {
                SupersededCompilerProgress::Incomplete
            }
            PrivateAuthoredProgram::Superseded(_) => {
                return Err(super::SessionTransitionReason::WrongPhase.into())
            }
        };
        let original = execution.original_source()?;
        let owner = execution.owner.clone();
        let settled = owner.with_source_transition(|_| {
            // Validate canonical custody again under the exclusive issuer lock.
            original.validate_local_source_issuer()?;
            execution.scope_lease.validate_local_source_issuer()?;
            if execution.owner_epoch != owner.epoch()
                || !self.scope_tree().is_live(execution.private_scope())
                || execution.private_scope().is_root()
            {
                return Err(super::SessionTransitionReason::OwnerChanged.into());
            }
            proof.validate_current(original.source_admission())?;
            let completed = execution.completed_values.lock();
            let mut bindings = completed
                .iter()
                .map(|(id, value)| DiscardedPrivateBinding {
                    id: *id,
                    name: value.name.clone(),
                })
                .collect::<Vec<_>>();
            if let PrivateAuthoredProgram::ReturnedAfterRetirement {
                bindings: returned, ..
            } = &state.authored
            {
                bindings.extend(returned.iter().cloned());
            }
            bindings.sort_by_key(|binding| binding.id.raw());
            let writes = DiscardedPrivateWrites {
                bindings,
                declarations: self.lib().scope_tip(execution.private_scope())
                    != execution.compiler_basis.admitted.declaration_tip,
                accepted_host_mounts: state.accepted_visible_revision,
                compiler_progress,
            };
            let complete = matches!(
                &state.authored,
                PrivateAuthoredProgram::Ready(_)
                    | PrivateAuthoredProgram::ReturnedAfterRetirement {
                        completion: ReturnedProgramCompletion::Complete,
                        ..
                    }
            );
            let empty = complete
                && writes.bindings.is_empty()
                && !writes.declarations
                && writes.accepted_host_mounts == 0;
            drop(completed);
            // No fallible work follows this terminal transition. Retiring the
            // private frame uses the existing root/native ownership accounting.
            let completed = std::mem::take(&mut *execution.completed_values.lock());
            if compiler_progress == SupersededCompilerProgress::Incomplete {
                if let Some(checked) = prefix_state.as_mut() {
                    checked.abort_after_source_retirement();
                }
            }
            state.phase = PrivateExecutionPhase::Superseded;
            let authored = std::mem::replace(
                &mut state.authored,
                PrivateAuthoredProgram::Superseded(match compiler_progress {
                    SupersededCompilerProgress::Checked => PrivateCheckedItemProgress::Completed,
                    SupersededCompilerProgress::TerminalPrefix => {
                        PrivateCheckedItemProgress::TerminalPrefix
                    }
                    SupersededCompilerProgress::Incomplete => PrivateCheckedItemProgress::Started,
                    _ => PrivateCheckedItemProgress::NotStarted,
                }),
            );
            let retirement = self.retire_scope_exclusive(
                execution.private_scope(),
                ScopeSourceRetirement::RetireSourceAdmission,
            );
            let host_progress = state.accepted_host_progress.take();
            let visible_hosts = std::mem::take(&mut state.unapplied_visible_hosts);
            let outcome = if empty {
                SupersededPrivateExecution::Empty { retirement }
            } else {
                SupersededPrivateExecution::Discarded { writes, retirement }
            };
            Ok::<_, SessionError>((outcome, completed, authored, host_progress, visible_hosts))
        });
        drop(state);
        drop(prefix_state);
        // Metadata may release native/source custody. Drop it only after all
        // issuer, private and prefix exclusion has been released.
        let (outcome, completed, authored, host_progress, visible_hosts) = settled?;
        drop((completed, authored, host_progress, visible_hosts));
        Ok(outcome)
    }

    pub(super) fn reconcile_private_visible_hosts(
        &mut self,
        execution: &PrivateExecutionAdmission,
        window: PrivateHostMountWindow,
    ) -> Result<Arc<super::inspection::InspectionWorldAssociation>, SessionError> {
        let association = self.current_private_world_association(execution)?;
        let (accepted_revision, unapplied_visible_hosts, prior_progress, frontier) = {
            let state = execution.state.lock();
            let phase_ok = window.admits(state.phase);
            let PrivateAuthoredProgram::Ready(frontier) = &state.authored else {
                return Err(SessionError::WorldCellPublicationIncomplete);
            };
            if !phase_ok || !frontier.matches_world(&association.world) {
                return Err(SessionError::StaleStagedDeclaration);
            }
            if state.accepted_visible_revision == state.applied_visible_revision {
                return Ok(association);
            }
            (
                state.accepted_visible_revision,
                state.unapplied_visible_hosts.clone(),
                state.accepted_host_progress.clone(),
                frontier.clone(),
            )
        };
        let completed = execution.completed_values.lock();
        let mut rows = unapplied_visible_hosts
            .iter()
            .map(|id| {
                completed
                    .get(id)
                    .cloned()
                    .map(|write| (*id, write))
                    .ok_or(SessionError::StaleStagedDeclaration)
            })
            .collect::<Result<Vec<_>, _>>()?;
        drop(completed);
        rows.sort_by_key(|(id, _)| id.raw());

        let mut bindings = Vec::with_capacity(rows.len());
        let mut processed = Vec::with_capacity(rows.len());
        for (id, write) in &rows {
            if self
                .resolve_in(execution.private_scope(), write.name())
                .is_none_or(|entry| entry.id != *id)
            {
                processed.push((*id, PrivateHostDeltaDisposition::Superseded));
                continue;
            }
            let entry = self
                .bindings()
                .get(*id)
                .filter(|entry| entry.scope == execution.private_scope() && write.matches(entry))
                .ok_or(SessionError::StaleStagedDeclaration)?;
            let mount = write
                .visible_host()
                .ok_or(SessionError::StaleStagedDeclaration)?;
            if mount.before.base.scope != execution.private_scope()
                || mount.after.base.scope != execution.private_scope()
                || !Arc::ptr_eq(&mount.before.world, &mount.after.world)
            {
                return Err(SessionError::StaleStagedDeclaration);
            }
            processed.push((*id, PrivateHostDeltaDisposition::Applied));
            bindings.push(match &write.proof {
                CertifiedPrivateValueProof::Execution(proof) => {
                    tidepool_toolchain::compiler_world::CompilerWorldHostBinding::from_checked_execution(
                        write.name(),
                        &entry.value.identity,
                        *id,
                        entry.scope.0,
                        proof.clone(),
                    )
                }
                CertifiedPrivateValueProof::HostInterface(proof) => {
                    tidepool_toolchain::compiler_world::CompilerWorldHostBinding::from_host_interface(
                        write.name(),
                        &entry.value.identity,
                        *id,
                        entry.scope.0,
                        proof.clone(),
                    )
                }
            });
        }
        let successor = association.world.with_visible_host_bindings_resuming(
            association.world.binding_scope(),
            bindings,
            prior_progress,
        )?;
        let successor_frontier = frontier.apply_host_successor(&successor)?;
        let successor_association = Arc::new(super::inspection::InspectionWorldAssociation {
            base: association.base.clone(),
            world: successor.world().clone(),
        });

        {
            let mut state = execution.state.lock();
            let phase_ok = window.admits(state.phase);
            if !phase_ok
                || state.accepted_visible_revision != accepted_revision
                || !matches!(&state.authored, PrivateAuthoredProgram::Ready(current)
                    if Arc::ptr_eq(current, &frontier))
                || self
                    .lib()
                    .tips
                    .get(&execution.private_scope())
                    .and_then(|tip| tip.inspection_world.live())
                    .is_none_or(|current| !Arc::ptr_eq(current, &association))
            {
                return Err(SessionError::StaleStagedDeclaration);
            }
            self.lib_mut()
                .tips
                .get_mut(&execution.private_scope())
                .expect("validated private World association")
                .inspection_world
                .install(successor_association.clone());
            for (id, disposition) in &processed {
                state.unapplied_visible_hosts.remove(id);
                tracing::debug!(target: "tidepool::session::private_host_mount",
                    binding = id.raw(), ?disposition, accepted_revision,
                    "private accepted host delta processed");
            }
            state.applied_visible_revision = accepted_revision;
            state.accepted_host_progress = Some(successor.progress().clone());
            state.authored = PrivateAuthoredProgram::Ready(successor_frontier);
        }
        tracing::debug!(
            target: "tidepool::session::private_host_mount",
            accepted_revision,
            applied_hosts = rows.len(),
            total_host_bindings = successor.progress().len(),
            "private preparation applied accepted visible hosts"
        );
        Ok(successor_association)
    }

    /// Issue the exact current prep state for a program with no hidden operand.
    pub fn prepare_private_execution_snapshot(
        &mut self,
        execution: Arc<PrivateExecutionAdmission>,
        residency: super::ResidentSessionResidency,
    ) -> Result<PrivatePreparationWork, SessionError> {
        self.prepare_private_execution_snapshot_with_input(execution, None, residency)
    }

    pub(super) fn prepare_private_execution_snapshot_with_input(
        &mut self,
        execution: Arc<PrivateExecutionAdmission>,
        input: Option<&PendingHostValueWrite>,
        residency: super::ResidentSessionResidency,
    ) -> Result<PrivatePreparationWork, SessionError> {
        residency.validate_for(self)?;
        let selected_input = input
            .map(|input| {
                input
                    .private_hidden_mount_key(self, &execution)
                    .map(|_| input.id)
            })
            .transpose()?;
        {
            let state = execution.state.lock();
            if state.phase != PrivateExecutionPhase::Open
                || !matches!(state.authored, PrivateAuthoredProgram::Ready(_))
                || !private_pending_is_ready(&state, selected_input)
            {
                return Err(SessionError::WorldCellPublicationIncomplete);
            }
        }
        let association = self
            .reconcile_private_visible_hosts(&execution, PrivateHostMountWindow::OpenExecution)?;
        let state = execution.state.lock();
        let frontier = match &state.authored {
            PrivateAuthoredProgram::Ready(frontier)
                if state.phase == PrivateExecutionPhase::Open
                    && state.accepted_visible_revision == state.applied_visible_revision
                    && frontier.matches_world(&association.world)
                    && private_pending_is_ready(&state, selected_input) =>
            {
                frontier.clone()
            }
            _ => return Err(SessionError::StaleStagedDeclaration),
        };
        let snapshot = ResidentSessionWork::new(
            PrivatePreparationSnapshot {
                execution: execution.clone(),
                association,
                accepted_revision: state.accepted_visible_revision,
                applied_revision: state.applied_visible_revision,
                frontier,
                selected_input,
            },
            residency,
        );
        Ok(snapshot)
    }

    pub fn private_publication_diagnostic(
        &self,
        execution: &PrivateExecutionAdmission,
    ) -> Result<tidepool_toolchain::compiler_world::PrivatePublicationDiagnostic, SessionError>
    {
        let association = self.current_private_world_association(execution)?;
        Ok(
            tidepool_toolchain::compiler_world::CompilerWorld::diagnose_private_publication(
                &association.world,
                &execution.compiler_basis.published.world,
                execution.accepted_host_progress(),
            ),
        )
    }

    /// The durable cell producer requires an already published exact owner
    /// surface. A local owner-to-scope association cannot authorize execution.
    pub fn begin_durable_private_execution(
        &mut self,
        owner: &super::RecoveryPublicOwner,
        public_scope: ScopeId,
    ) -> Result<PrivateExecutionAdmission, SessionError> {
        self.validate_durable_public_admission(owner, public_scope)?;
        self.begin_private_execution(public_scope)
    }

    pub fn durable_public_readiness(
        &self,
        owner: &super::RecoveryPublicOwner,
        public_scope: ScopeId,
    ) -> Result<Arc<RuntimeDurablePublicReadiness>, SessionError> {
        self.validate_durable_public_admission(owner, public_scope)?;
        Ok(self.prepare_durable_public_readiness(
            owner,
            public_scope,
            self.admission_owner().epoch(),
        ))
    }

    pub(super) fn prepare_durable_public_readiness(
        &self,
        owner: &super::RecoveryPublicOwner,
        public_scope: ScopeId,
        owner_epoch: u64,
    ) -> Arc<RuntimeDurablePublicReadiness> {
        let state = self
            .lib()
            .durable_graph
            .as_ref()
            .expect("validated durable graph");
        Arc::new(RuntimeDurablePublicReadiness {
            owner: self.admission_owner().clone(),
            owner_epoch,
            session: self.lib().session_id(),
            durable: owner.clone(),
            scope: public_scope,
            store: Arc::downgrade(&state.store),
            attachment: Arc::downgrade(&state.readiness_lifetime),
        })
    }

    pub(super) fn validate_durable_public_admission(
        &self,
        owner: &super::RecoveryPublicOwner,
        public_scope: ScopeId,
    ) -> Result<PublicVisibilitySnapshot, SessionError> {
        use super::DurablePublicAdmissionFailure as Failure;
        let fail = |reason| SessionError::InvalidDurablePublicAdmission {
            owner: owner.clone(),
            scope: public_scope,
            reason,
        };
        let lib = self.require_lib()?;
        let state = lib
            .durable_graph
            .as_ref()
            .ok_or_else(|| fail(Failure::MissingGraph))?;
        let retained = state
            .owner
            .as_ref()
            .ok_or_else(|| fail(Failure::MissingRunOwner))?;
        retained.validate_owner()?;
        let snapshot = self
            .public_visibility_snapshot_in(public_scope)
            .ok_or(SessionError::DeadScope(public_scope))?;
        if !lib.validate_recovered_public_owner(owner)? {
            return Err(fail(Failure::MissingSurface));
        }
        let surface = state
            .graph
            .surface(owner)
            .map_err(|error| super::recovery::graph_error(&state.path, error))?
            .ok_or_else(|| fail(Failure::MissingSurface))?;
        let mapped = lib.durable_public_scopes.get(owner).copied();
        if mapped != Some(public_scope) {
            return Err(fail(Failure::Scope { mapped }));
        }
        let current =
            (snapshot.declaration_tip != Generation(0)).then_some(snapshot.declaration_tip);
        if surface.declaration_root != current {
            return Err(fail(Failure::DeclarationTip {
                published: surface.declaration_root,
                current,
            }));
        }
        if surface.epoch != snapshot.epoch {
            return Err(fail(Failure::Epoch {
                published: surface.epoch,
                current: snapshot.epoch,
            }));
        }
        retained.validate_owner()?;
        Ok(snapshot)
    }

    // boundary: see CELL-PREPARATION-BOUNDARY.md
    /// Begin private execution from the session's actual published World.
    /// Original source A is the issuing source transaction's lease; target B
    /// is the detached private placement captured below. A missing world is a
    /// missing realization, not a finite logical base: the existing source and
    /// inspection-world owner must publish one before this entry is used.
    pub fn begin_private_execution(
        &mut self,
        public_scope: ScopeId,
    ) -> Result<PrivateExecutionAdmission, SessionError> {
        let original_source = self
            .source_transaction
            .as_ref()
            .ok_or(super::SourceAdmissionError::MissingTransaction)?
            .source
            .clone();
        let source = self
            .require_lib()?
            .tips
            .get(&public_scope)
            .and_then(|state| state.inspection_world.live())
            .map(|association| association.base.source.clone())
            .ok_or(SessionError::MissingPublishedCompilerWorld(public_scope))?;
        self.begin_world_private_execution(public_scope, &source, &original_source)
    }

    /// Borrow the published world only for the actual requesting source and
    /// original canonical lease. Neither compiler inputs nor visibility are rebuilt.
    // boundary: see CELL-PREPARATION-BOUNDARY.md
    pub(crate) fn begin_world_private_execution(
        &mut self,
        public_scope: ScopeId,
        source: &super::GenerationArtifactReference,
        original_source: &Arc<RuntimeOriginalSource>,
    ) -> Result<PrivateExecutionAdmission, SessionError> {
        let transaction = self
            .source_transaction
            .as_ref()
            .ok_or(super::SourceAdmissionError::MissingTransaction)?;
        transaction.admit_original(original_source, None)?;
        let published = self
            .require_lib()?
            .tips
            .get(&public_scope)
            .and_then(|state| state.inspection_world.live())
            .filter(|association| {
                self.inspection_world_base_is_current(&association.base, source, original_source)
            })
            .cloned()
            .ok_or(SessionError::MissingPublishedCompilerWorld(public_scope))?;
        let custody = published.base.acquire_leases()?;
        let admitted = self
            .public_visibility_snapshot_in(public_scope)
            .ok_or(SessionError::DeadScope(public_scope))?;
        let admitted_context = self.lib().current_exact_context_in(public_scope);
        let source = published.base.source.clone();
        self.begin_private_execution_with_world(
            public_scope,
            WorldExecutionAdmissionFacts {
                published,
                source,
                original_source: custody.original_source,
                public_target: custody.target,
                admitted,
                admitted_context,
            },
        )
    }

    fn begin_private_execution_with_world(
        &mut self,
        public_scope: ScopeId,
        world: WorldExecutionAdmissionFacts,
    ) -> Result<PrivateExecutionAdmission, SessionError> {
        self.admit_source_work_in(public_scope)?;

        let store = self.held_admission_store()?;
        super::generation_lease::requested_end(self.val_gen(), 1)?;
        self.reap_admission_leases();
        let durable_owner = self
            .lib()
            .durable_public_scopes
            .iter()
            .find_map(|(owner, scope)| (*scope == public_scope).then(|| owner.clone()));
        let public_tip = self.lib().scope_tip(public_scope);
        let admission = store
            .as_ref()
            .map(|store| store.begin_native_transition())
            .transpose()
            .map_err(|error| SessionError::RecoveryStore(Box::new(error)))?;
        self.lib_mut().seed_scope(public_scope, public_tip);
        let private_scope =
            self.mint_world_execution_scope(public_scope, &world.admitted.source_selection)?;
        let result = (|| {
            // The exact newly minted scope has not escaped. The canonical lease
            // queues release on unwind; ordinary refusal retires it below after
            // all source/private guards have released.
            let scope_lease = self.prepared_lexical_scope_lease(private_scope)?;
            super::complete_native_transition(admission)?;
            let compiler_basis = PrivateExecutionCompilerBasis {
                published: world.published,
                private_key: self
                    .compile_view_key_in(private_scope)
                    .ok_or(SessionError::StaleStagedDeclaration)?,
                source: world.source,
                original_source: world.original_source,
                public_target: world.public_target,
                admitted: world.admitted,
                admitted_context: world.admitted_context,
            };
            let binding_tip = self
                .binding_tip_id(private_scope)
                .expect("detached scope captures a binding tip");
            let frontier = compiler_basis.published.world.private_frontier();
            let prepared = PrivateExecutionAdmission {
                library: self.lib().compile_view_identity,
                session: self.lib().session_id(),
                owner: self.admission_owner().clone(),
                owner_epoch: self.admission_owner().epoch(),
                durable_owner,
                scope_lease,
                public_scope,
                private_scope,
                compiler_basis,
                binding_tip,
                completed_values: parking_lot::Mutex::new(std::collections::HashMap::new()),
                state: Arc::new(parking_lot::Mutex::new(PrivateExecutionState {
                    phase: PrivateExecutionPhase::Open,
                    authored: PrivateAuthoredProgram::Ready(frontier),
                    accepted_visible_revision: 0,
                    applied_visible_revision: 0,
                    unapplied_visible_hosts: std::collections::HashSet::new(),
                    accepted_host_progress: None,
                    pending_hosts: std::collections::HashMap::new(),
                })),
                final_intent: parking_lot::Mutex::new(None),
            };
            prepared
                .scope_lease
                .private_lifecycle
                .set(Arc::downgrade(&prepared.state))
                .map_err(|_| SessionError::StaleStagedDeclaration)?;
            let admission = store
                .as_ref()
                .map(|store| store.begin_native_transition())
                .transpose()
                .map_err(|error| SessionError::RecoveryStore(Box::new(error)))?;
            super::complete_native_transition(admission)?;
            // Detached runtime placement borrows the SAME published compiler World.
            // A different runtime scope does not invent a compiler product or ID.
            let facts = prepared.world_execution_facts();
            RuntimeOriginalSource::with_sources_and_targets(
                [facts.original_source.clone()],
                [prepared.scope_lease.clone(), facts.public_target.clone()],
                |sources, _| {
                    super::RuntimeSourceAdmission::with_open_admissions(
                        sources.iter().map(|source| source.source_admission()),
                        || {
                            if !Arc::ptr_eq(&prepared.owner, self.admission_owner())
                                || prepared.owner_epoch != self.admission_owner().epoch()
                                || !self.inspection_world_base_is_current(
                                    &facts.published.base,
                                    &facts.source,
                                    &facts.original_source,
                                )
                            {
                                return Err(SessionError::WorldCellPublicationBaseStale);
                            }
                            let key = self
                                .compile_view_key_in(private_scope)
                                .ok_or(SessionError::StaleStagedDeclaration)?;
                            if &key != prepared.world_basis()?.1 {
                                return Err(SessionError::StaleStagedDeclaration);
                            }
                            let association = Arc::new(
                                super::inspection::InspectionWorldAssociation {
                                    base: super::inspection::InspectionWorldBase {
                                        scope: private_scope,
                                        key,
                                        binding_snapshot: Arc::new(
                                            self.bindings()
                                                .scope_snapshot(self.scope_tree(), private_scope)
                                                .map_err(
                                                    SessionError::InvalidPublicBindingPromotion,
                                                )?,
                                        ),
                                        owner: prepared.owner.clone(),
                                        epoch: prepared.owner_epoch,
                                        source: facts.source.clone(),
                                        original_source:
                                            super::inspection::InspectionWorldSourceObservation::new(
                                                &facts.original_source,
                                            ),
                                        target:
                                            super::inspection::InspectionWorldLeaseObservation::new(
                                                &prepared.scope_lease,
                                            ),
                                    },
                                    world: facts.published.world.clone(),
                                },
                            );
                            self.lib_mut()
                                .tips
                                .entry(private_scope)
                                .or_default()
                                .inspection_world
                                .install(association);
                            Ok(())
                        },
                    )
                },
            )??;
            Ok(prepared)
        })();
        if result.is_err() {
            self.release_lexical_scope_resources(private_scope);
        }
        result
    }

    /// An explicitly local public surface cannot reuse an initialized durable
    /// owner's scope. The admission remembers this choice through finalization.
    pub fn begin_ephemeral_private_execution(
        &mut self,
        public_scope: ScopeId,
    ) -> Result<PrivateExecutionAdmission, SessionError> {
        if self
            .require_lib()?
            .durable_public_scopes
            .values()
            .any(|scope| *scope == public_scope)
        {
            return Err(SessionError::WrongPublicManifestTicket);
        }
        self.begin_private_execution(public_scope)
    }

    fn host_carrier_refusal(
        &self,
        scope: ScopeId,
        reason: HostCarrierAdmissionFailure,
    ) -> SessionError {
        SessionError::InvalidHostCarrierAdmission {
            owner: self.admission_owner().identity,
            owner_epoch: self.admission_owner().epoch(),
            scope,
            reason,
        }
    }

    // boundary: see CELL-PREPARATION-BOUNDARY.md
    /// Reserve using the preparation that actually ran the parser. A later
    /// readiness check cannot supply a replacement for this plan's input.
    pub fn admit_world_planned_cell_with_input(
        &mut self,
        execution: Arc<PrivateExecutionAdmission>,
        plan: super::turn::RuntimeWorldCellPlan,
        input: Option<&PendingHostValueWrite>,
    ) -> Result<CellAdmissionWork, SessionError> {
        let (
            plan,
            super::turn::WorldCellPreparation::Private(PrivateCellPreparation {
                snapshot,
                operand,
            }),
        ) = plan.into_parts()
        else {
            return Err(SessionError::StaleStagedDeclaration);
        };
        snapshot.residency().validate_for(self)?;
        if !Arc::ptr_eq(snapshot.execution(), &execution) {
            return Err(SessionError::StaleStagedDeclaration);
        }
        snapshot.ensure_current()?;
        match (&operand, input, plan.operand()) {
            (Some(operand), Some(input), Some(compiler)) if operand.matches(input, compiler) => {}
            (None, None, None) => {}
            _ => {
                tracing::debug!(
                    target: "tidepool::session::private_host_mount",
                    "private cell operand differs from its mount"
                );
                return Err(SessionError::StaleStagedDeclaration);
            }
        }
        let scope = execution.private_scope();
        self.reap_admission_leases();
        let stale_reason = if !Arc::ptr_eq(&execution.owner, self.admission_owner()) {
            Some("owner")
        } else if execution.owner_epoch != self.admission_owner().epoch() {
            Some("epoch")
        } else if !self.has_lib() {
            Some("library absent")
        } else if execution.session() != self.lib().session_id() {
            Some("session")
        } else if execution.library != self.lib().compile_view_identity {
            Some("compile view")
        } else {
            None
        };
        if let Some(reason) = stale_reason {
            tracing::debug!(
                target: "tidepool::session::private_host_mount",
                %reason,
                "private cell admission identity refused"
            );
            return Err(SessionError::StaleStagedDeclaration);
        }
        let original_source = execution.compiler_basis.original_source.clone();
        let source = execution.compiler_basis.source.clone();
        let world = snapshot.world();
        let current_private_key = self
            .compile_view_key_in(scope)
            .ok_or(SessionError::StaleStagedDeclaration)?;
        let hidden_mount_key = input
            .map(|input| input.private_hidden_mount_key(self, &execution))
            .transpose()?;
        let stale_reason = if hidden_mount_key
            .as_ref()
            .is_some_and(|key| *key != current_private_key)
        {
            Some("private key")
        } else if self
            .lib()
            .tips
            .get(&scope)
            .and_then(|tip| tip.inspection_world.live())
            .is_none_or(|association| !Arc::ptr_eq(association, snapshot.association()))
        {
            Some("preparation association")
        } else if !Arc::ptr_eq(plan.world().restoration(), world.restoration()) {
            Some("world restoration")
        } else if plan.world().logical_id() != world.logical_id() {
            Some("world identity")
        } else {
            None
        };
        if let Some(reason) = stale_reason {
            tracing::debug!(
                target: "tidepool::session::private_host_mount",
                %reason,
                "private cell admission world refused"
            );
            return Err(SessionError::StaleStagedDeclaration);
        }
        let residency = snapshot.residency().clone();
        self.reserve_world_cell(
            scope,
            plan,
            operand,
            RuntimeCellPurpose::PrivateExecution(execution.clone()),
            execution.retained_lexical_scope(),
            original_source,
            source,
            execution.session(),
            snapshot.association().clone(),
            Some(snapshot.facts().clone()),
            residency,
        )
    }

    // boundary: see CELL-PREPARATION-BOUNDARY.md
    /// Reserve against the host target that selected the parser World. A new
    /// preparation of an identical World cannot replace an earlier host mount.
    pub fn admit_world_planned_host_carrier(
        &mut self,
        plan: super::turn::RuntimeWorldCellPlan,
        binding: String,
        expected: super::resident::HostBindingType,
        authority_digest: [u8; 32],
    ) -> Result<CellAdmissionWork, SessionError> {
        let (
            plan,
            super::turn::WorldCellPreparation::Host(HostCellPreparation { target, custody }),
        ) = plan.into_parts()
        else {
            return Err(SessionError::StaleStagedDeclaration);
        };
        custody.residency.validate_for(self)?;
        self.reap_admission_leases();
        let scope = target.association().base.scope;
        let (published, private_preparation) = match target {
            HostCellTarget::Published(captured) => {
                let current = self.published_host_association(scope)?;
                if !Arc::ptr_eq(&current.world, &captured.world) {
                    return Err(SessionError::StaleStagedDeclaration);
                }
                (captured, None)
            }
            HostCellTarget::Private(preparation) => {
                self.validate_private_host_carrier(&preparation)?;
                if !matches!(&preparation.constructor, PrivateHostConstructor::Checked { authority_digest: prepared } if authority_digest == *prepared)
                {
                    return Err(SessionError::StaleStagedDeclaration);
                }
                (preparation.association.clone(), Some(preparation))
            }
        };
        if plan.operand().is_some() {
            return Err(SessionError::StaleStagedDeclaration);
        }
        use tidepool_toolchain::cell_plan::ParsedCellPlanKind as Kind;
        if !self.scope_tree().is_live(scope) {
            return Err(SessionError::DeadScope(scope));
        }
        let shape_refusal = plan
            .items()
            .iter()
            .enumerate()
            .find(|(index, item)| item.index() != *index)
            .map(|(position, item)| HostCarrierAdmissionFailure::ItemOrder {
                position,
                observed: item.index(),
            })
            .or_else(|| {
                (plan.items().len() != 1
                    || plan.items()[0].kind() != Kind::Bind
                    || plan.items()[0].binders() != [binding.as_str()])
                .then(|| HostCarrierAdmissionFailure::Shape {
                    items: plan.items().len(),
                    first: plan.items().first().map(|item| item.kind()),
                    binders: plan.items().first().map_or(0, |item| item.binders().len()),
                })
            });
        if let Some(reason) = shape_refusal {
            return Err(self.host_carrier_refusal(scope, reason));
        }
        if !Arc::ptr_eq(plan.world().restoration(), published.world.restoration())
            || plan.world().logical_id() != published.world.logical_id()
        {
            return Err(SessionError::StaleStagedDeclaration);
        }
        let session = self.lib().session_id();
        self.reserve_world_cell(
            scope,
            plan,
            None,
            RuntimeCellPurpose::HostCarrier {
                binding,
                expected,
                authority_digest,
                private_preparation,
            },
            custody.target,
            custody.original_source,
            published.base.source.clone(),
            session,
            published,
            None,
            custody.residency,
        )
    }

    /// Shared reservation kernel for a parser plan issued in a held World.
    /// Every ordered item is reserved once against the current source
    /// transaction origin; the plan claims its one-shot issuance gate.
    fn reserve_world_cell(
        &mut self,
        scope: ScopeId,
        plan: Arc<tidepool_toolchain::cell_plan::CompilerWorldCellPlan>,
        operand: Option<Arc<RuntimeWorldCellOperand>>,
        purpose: RuntimeCellPurpose,
        retained_scope: Arc<RuntimeLexicalScopeLease>,
        original_source: Arc<RuntimeOriginalSource>,
        source: Arc<super::GenerationArtifactReference>,
        session: super::SessionId,
        association: Arc<super::inspection::InspectionWorldAssociation>,
        preparation: Option<Arc<PrivatePreparationSnapshot>>,
        residency: super::ResidentSessionResidency,
    ) -> Result<CellAdmissionWork, SessionError> {
        residency.validate_for(self)?;
        use tidepool_toolchain::cell_plan::ParsedCellPlanKind as Kind;
        use tidepool_toolchain::cell_plan::WorldCellReservationRequest as Request;

        self.validate_lexical_scope_lease(scope, &retained_scope)?;
        if association.base.scope != scope
            || !self.inspection_world_base_is_current(&association.base, &source, &original_source)
            || !association.base.target.matches(&retained_scope)
        {
            return Err(SessionError::StaleStagedDeclaration);
        }
        let transaction = self
            .source_transaction
            .as_ref()
            .ok_or(super::SourceAdmissionError::MissingTransaction)?;
        transaction.admit_original(&original_source, Some(retained_scope.clone()))?;
        if plan
            .items()
            .iter()
            .enumerate()
            .any(|(index, item)| item.index() != index)
        {
            return Err(SessionError::StaleStagedDeclaration);
        }
        let store = self.held_admission_store()?;
        let declaration_count = plan
            .items()
            .iter()
            .filter(|item| matches!(item.kind(), Kind::Prologue | Kind::Declaration))
            .count();
        let native_count = u64::try_from(
            plan.items()
                .iter()
                .filter(|item| item.kind() == Kind::Bind)
                .count(),
        )
        .map_err(|_| SessionError::StaleStagedDeclaration)?;
        let last_value = super::generation_lease::requested_end(self.val_gen(), native_count)?;
        super::generation_lease::requested_end(last_value, 1)?;
        let declaration_count_u64 =
            u64::try_from(declaration_count).map_err(|_| SessionError::StaleStagedDeclaration)?;
        self.lib()
            .log
            .generation()
            .0
            .checked_add(declaration_count_u64)
            .ok_or(SessionError::StaleStagedDeclaration)?;
        let mut reserved_generations = Vec::new();
        reserved_generations
            .try_reserve_exact(declaration_count)
            .map_err(|_| SessionError::StaleStagedDeclaration)?;
        let mut requests = Vec::new();
        requests
            .try_reserve_exact(plan.items().len())
            .map_err(|_| SessionError::StaleStagedDeclaration)?;
        {
            let admission = store
                .as_ref()
                .map(|store| store.begin_native_transition())
                .transpose()
                .map_err(|error| SessionError::RecoveryStore(Box::new(error)))?;
            self.ensure_machine_incarnation();
            super::complete_native_transition(admission)?;
        }
        if self.lib().durable_graph.is_some() {
            reserved_generations = self
                .lib_mut()
                .reserve_declaration_generations_durable(declaration_count)?;
        } else {
            for _ in 0..declaration_count {
                reserved_generations.push(self.lib_mut().log.reserve());
            }
        }
        let (initial_value_generation, _) = self.reserve_value_generations(native_count)?;
        let mut declarations = reserved_generations.iter().copied();
        let mut next_value = initial_value_generation.0;
        for item in plan.items() {
            let request = match item.kind() {
                Kind::Prologue => Request::Prologue {
                    declaration: declarations
                        .next()
                        .ok_or(SessionError::StaleStagedDeclaration)?
                        .0,
                },
                Kind::Declaration => Request::Declaration {
                    declaration: declarations
                        .next()
                        .ok_or(SessionError::StaleStagedDeclaration)?
                        .0,
                },
                Kind::Bind => {
                    let value = next_value;
                    next_value += 1;
                    let module = tidepool_repr::SessionModule::val(Generation(value)).module_name();
                    let mut bindings = Vec::new();
                    bindings
                        .try_reserve_exact(item.binders().len())
                        .map_err(|_| SessionError::StaleStagedDeclaration)?;
                    for name in item.binders() {
                        let id = tidepool_repr::SessionVarId::from_extract(
                            tidepool_codegen::prepared_program::session_var_id(&module, name),
                        );
                        bindings.push((name.clone(), id));
                    }
                    Request::Bind { value, bindings }
                }
                Kind::Expression => Request::Expression,
            };
            requests.push(request);
        }
        self.validate_new_binding_ids(requests.iter().flat_map(|request| {
            let bindings = match request {
                Request::Bind { bindings, .. } => bindings.as_slice(),
                Request::Expression | Request::Prologue { .. } | Request::Declaration { .. } => &[],
            };
            bindings.iter().map(|(_, id)| *id)
        }))?;
        let mut authorization = Vec::new();
        purpose.frame_authorization(&mut |bytes| authorization.push(bytes.to_vec()));
        let transaction = self
            .source_transaction
            .as_ref()
            .ok_or(super::SourceAdmissionError::MissingTransaction)?;
        let subject =
            tidepool_toolchain::cell_plan::WorldCellAdmissionSubject::for_source_transaction(
                transaction.origin(),
                *self.admission_owner().identity.as_bytes(),
                self.admission_owner().epoch(),
                session.0,
                scope.0,
                authorization,
            )?;
        let token = plan.issue_admission_token(subject, requests)?;
        let reservation = plan.reserve(token)?;
        let digest = tidepool_toolchain::checked_cell::AdmissionDigest::finalize(
            *reservation.admission_digest(),
        )
        .map_err(SessionError::Compile)?;
        let has_declarations = reservation.items().iter().any(|item| {
            matches!(
                item.slot(),
                tidepool_toolchain::checked_cell::CheckedPlannedCellSlot::Prologue { .. }
                    | tidepool_toolchain::checked_cell::CheckedPlannedCellSlot::Declaration { .. }
            )
        });
        let basis = has_declarations
            .then(|| {
                super::lexical_projection::CapturedDeclarationBasis::capture_private(
                    self.lib(),
                    scope,
                )
            })
            .transpose()?;
        Ok(ResidentSessionWork::new(
            RuntimeCellAdmission {
                owner: self.admission_owner().clone(),
                owner_epoch: self.admission_owner().epoch(),
                session,
                purpose,
                _retained_scope: retained_scope,
                prefix_started: std::sync::atomic::AtomicBool::new(false),
                scope,
                reserved_generations,
                initial_value_generation,
                declarations: RuntimeCellDeclarations {
                    root: self.lib().root.clone(),
                    basis,
                    prepared_declarations: std::sync::OnceLock::new(),
                },
                compiler_basis: RuntimeWorldCellInputs {
                    reservation,
                    preparation,
                    association,
                    source,
                    original_source,
                    historical_native_sources: self
                        .lib()
                        .tips
                        .get(&scope)
                        .ok_or(SessionError::StaleStagedDeclaration)?
                        .native_sources
                        .clone(),
                    _operand: operand,
                },
                digest,
            },
            residency,
        ))
    }

    /// Capture the current private environment before freezing its recipe.
    /// Trusted setup mounts may extend this scope before whole-cell admission.
    pub fn compile_view_for_execution(
        &self,
        execution: &PrivateExecutionAdmission,
    ) -> Result<SessionCompileView, SessionError> {
        if !Arc::ptr_eq(&execution.owner, self.admission_owner())
            || execution.owner_epoch != self.admission_owner().epoch()
            || !self.has_lib()
            || execution.session() != self.lib().session_id()
            || execution.library != self.lib().compile_view_identity
        {
            return Err(SessionError::StaleStagedDeclaration);
        }
        execution.view()?;
        super::generation_lease::requested_end(self.val_gen(), 1)?;
        self.compile_view_in(execution.private_scope())
            .map(SessionCompileView::with_scoped_injection)
            .ok_or(SessionError::DeadScope(execution.private_scope()))
    }
}

/// Exercise native-only fixtures under the actual source owner. No GHC request is expected.
#[cfg(test)]
pub(super) fn native_source_action<T>(
    session: &mut PersistentSession,
    source: &Arc<RuntimeLexicalScopeLease>,
    action: impl FnOnce(&mut PersistentSession) -> T,
) -> T {
    let settled = session
        .with_source_compiler_transaction(
            source.original_source().clone(),
            tidepool_toolchain::artifacts::CompileWorkload::Foreground,
            crate::CompilerTransactionCancellation::new(),
            None,
            |_| {},
            |session, _| action(session),
        )
        .unwrap()
        .into_outcome();
    assert_eq!(settled.close, crate::CompilerTransactionClose::NotStarted);
    settled.action
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::{ModuleEnv, SessionId, SessionLib};

    #[test]
    fn source_traversal_metrics_count_shared_diamond_and_repeated_roots() {
        use tidepool_toolchain::timing::{HostWorkCounter as Counter, HostWorkObservation};
        let mut session = PersistentSession::new(None, 1024);
        let root = session.mint_notebook_scope_with_lease(None).unwrap();
        let left = session
            .mint_notebook_scope_with_lease(Some(root.clone()))
            .unwrap();
        let right = session
            .mint_notebook_scope_with_lease(Some(root.clone()))
            .unwrap();
        // The actual source transaction adds the second arm of the diamond.
        let tip = native_source_action(&mut session, &right, |session| {
            session
                .mint_notebook_scope_with_lease(Some(left.clone()))
                .unwrap()
        });
        let observation = HostWorkObservation::new();
        observation.scope(|| {
            RuntimeOriginalSource::with_sources_and_targets(
                [tip.original_source().clone(), tip.original_source().clone()],
                [tip.clone(), tip.clone()],
                |sources, leases| {
                    assert_eq!(sources.len(), 4);
                    assert_eq!(leases.len(), 3);
                    super::super::RuntimeSourceAdmission::with_open_admissions(
                        sources.iter().map(|source| source.source_admission()),
                        || (),
                    )
                },
            )
            .unwrap();
        });
        let work = observation.snapshot();
        for (counter, expected) in [
            (Counter::SourceDagNode, 4),
            (Counter::SourceDagEdge, 4),
            (Counter::SourceDagDuplicate, 5),
            (Counter::SourceDagMembershipComparison, 14),
            (Counter::LexicalDagNode, 3),
            (Counter::LexicalDagEdge, 2),
            (Counter::LexicalDagDuplicate, 1),
            (Counter::LexicalDagMembershipComparison, 3),
            (Counter::GateDagNode, 4),
            (Counter::GateDagEdge, 3),
            (Counter::GateDagDuplicate, 3),
            (Counter::GateDagMembershipComparison, 10),
        ] {
            assert_eq!(work.get(counter), expected, "{counter:?}");
        }
        // Observation changes neither refusal nor unwind propagation.
        observation.scope(|| {
            assert!(matches!(
                RuntimeOriginalSource::with_sources_and_targets(
                    [tip.original_source().clone()],
                    [],
                    |_, _| Err::<(), _>(super::super::SourceAdmissionError::StaleSourceLease)
                ),
                Err(super::super::SourceAdmissionError::StaleSourceLease)
            ));
            assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                RuntimeOriginalSource::with_sources_and_targets(
                    [tip.original_source().clone()],
                    [],
                    |_, _| -> Result<(), super::super::SourceAdmissionError> {
                        panic!("observed action unwind")
                    },
                )
            }))
            .is_err());
        });
        tip.validate_lexical_issuer().unwrap();
        tip.with_open_source_admission(|| ()).unwrap();
    }

    #[test]
    fn source_traversal_metrics_count_chain_without_collapsing_shared_gate_leases() {
        use tidepool_toolchain::timing::{HostWorkCounter as Counter, HostWorkObservation};
        let mut session = PersistentSession::new(None, 1024);
        let root = session.mint_notebook_scope_with_lease(None).unwrap();
        let child_scope = session.mint_scope(root.scope()).unwrap();
        let child = session.adopt_initial_notebook_scope(child_scope).unwrap();
        assert!(root.source_admission().same_owner(child.source_admission()));
        let observation = HostWorkObservation::new();
        observation.scope(|| child.with_open_source_admission(|| ()).unwrap());
        let work = observation.snapshot();
        assert_eq!(work.get(Counter::SourceDagNode), 2);
        assert_eq!(work.get(Counter::SourceDagEdge), 1);
        assert_eq!(work.get(Counter::LexicalDagNode), 2);
        assert_eq!(work.get(Counter::LexicalDagEdge), 1);
        assert_eq!(work.get(Counter::GateDagNode), 1);
        assert_eq!(work.get(Counter::GateDagDuplicate), 1);
    }

    #[test]
    fn original_source_survives_lexical_resource_release_without_retaining_native_roots() {
        let root = tempfile::tempdir().unwrap();
        let lib =
            SessionLib::open(SessionId(984), root.path(), ModuleEnv::standalone_default()).unwrap();
        let mut session = PersistentSession::new(Some(lib), 1024 * 1024);
        let lease = session.mint_isolated_scope_with_lease().unwrap();
        let scope = lease.scope();
        let original = lease.original_source().clone();
        let gate = original.source_admission().clone();
        let (id, handle) = native_source_action(&mut session, &lease, |session| {
            let value = crate::session::prepared::tests::rooted_publication_fixture(
                session,
                "sourceOwned",
                992,
            );
            let id = value.id;
            let handle = value.value.handle;
            session.bind_in(scope, value).unwrap();
            (id, handle)
        });
        assert!(session.bindings().get(id).is_some());
        let roots = session.persistent_roots_count();
        assert!(roots > 0);
        drop(lease);
        session.reap_admission_leases();
        assert!(!session.scope_tree().is_live(scope));
        assert!(session.bindings().get(id).is_none());
        assert!(session
            .prepared()
            .unwrap()
            .prepared_handle_of(handle.raw())
            .is_none());
        assert!(session.persistent_roots_count() < roots);
        original.with_open_source_admission(|| ()).unwrap();
        drop(original);
        session.reap_admission_leases();
        assert!(!session
            .admission_owner()
            .lexical_leases
            .lock()
            .contains_key(&scope));
        assert!(gate.admit().is_err());
    }

    #[test]
    fn original_source_and_target_guard_refuses_cutoff_and_stale_target_independently() {
        let mut session = PersistentSession::new(None, 1024);
        let lease = session.mint_isolated_scope_with_lease().unwrap();
        let original = lease.original_source().clone();
        let scope = lease.scope();
        let target = session.mint_isolated_scope_with_lease().unwrap();
        original.with_open_target(&target, || ()).unwrap();
        drop(lease);
        session.reap_admission_leases();
        original.with_open_target(&target, || ()).unwrap();
        let run = || {
            original.with_source_compiler_transaction(
                tidepool_toolchain::artifacts::CompileWorkload::Foreground,
                crate::CompilerTransactionCancellation::new(),
                None,
                |_| {},
                |owner, _| owner.admit(Some(target.clone())),
            )
        };
        let admitted = run().unwrap().into_outcome();
        assert_eq!(admitted.close, crate::CompilerTransactionClose::NotStarted);
        admitted.action.unwrap();
        let _fence = original.source_admission().fence().unwrap();
        assert!(matches!(
            run().unwrap().into_outcome().action,
            Err(super::super::SourceAdmissionError::Closed { .. })
        ));
        let retired = session.retire_scope(scope);
        assert_eq!(retired.scopes_retired, 0);
        assert_eq!(retired.bindings_retired, 0);
        assert_eq!(retired.roots_released, 0);
        assert!(matches!(
            original.with_open_target(&target, || ()),
            Err(super::super::SourceAdmissionError::StaleSourceLease)
        ));
        assert!(matches!(
            run(),
            Err(super::super::SourceAdmissionError::StaleSourceLease)
        ));
        target
            .original_source()
            .with_open_target(&target, || ())
            .unwrap();
        session.retire_scope(target.scope());
        assert!(target
            .original_source()
            .with_open_target(&target, || ())
            .is_err());
    }

    #[test]
    fn automatic_ancestor_reap_invalidates_child_target_but_keeps_its_source() {
        let mut session = PersistentSession::new(None, 1024);
        let parent = session.mint_isolated_scope();
        let child = session.mint_scope(parent).unwrap();
        let child_lease = session.adopt_initial_notebook_scope(child).unwrap();
        assert!(child_lease.prerequisites().is_empty());
        let child_source = child_lease.original_source().clone();
        let parent_lease = session.adopt_initial_notebook_scope(parent).unwrap();
        let target = session.mint_isolated_scope_with_lease().unwrap();
        child_source.with_open_target(&child_lease, || ()).unwrap();
        drop(parent_lease);
        session.reap_admission_leases();
        assert!(!session.scope_tree().is_live(parent));
        assert!(!session.scope_tree().is_live(child));
        assert!(child_lease.validate_lexical_issuer().is_err());
        assert!(child_source.with_open_target(&child_lease, || ()).is_err());
        child_source.with_open_target(&target, || ()).unwrap();
        assert!(session.adopt_initial_notebook_scope(child).is_err());
        child_source.with_open_target(&target, || ()).unwrap();
        let retired = session.retire_scope(child);
        assert_eq!(retired.scopes_retired, 0);
        assert_eq!(retired.roots_released, 0);
        assert!(child_source.with_open_target(&target, || ()).is_err());
    }

    #[test]
    fn token_only_transaction_adds_source_prerequisite_without_a_lexical_parent() {
        let mut session = PersistentSession::new(None, 1024);
        let original_lease = session.mint_isolated_scope_with_lease().unwrap();
        let original_scope = original_lease.scope();
        let original = original_lease.original_source().clone();
        let settled = session
            .with_source_compiler_transaction(
                original.clone(),
                tidepool_toolchain::artifacts::CompileWorkload::Foreground,
                crate::CompilerTransactionCancellation::new(),
                None,
                |_| {},
                |session, _| session.mint_isolated_scope_with_lease(),
            )
            .unwrap()
            .into_outcome();
        assert_eq!(settled.close, crate::CompilerTransactionClose::NotStarted);
        let target = settled.action.unwrap();
        assert!(target.prerequisites().is_empty());
        assert!(target
            .original_source()
            .prerequisites
            .iter()
            .any(|source| Arc::ptr_eq(source, &original)));
        drop(original_lease);
        session.reap_admission_leases();
        assert!(!session.scope_tree().is_live(original_scope));
        target.validate_lexical_issuer().unwrap();
        target.with_open_source_admission(|| ()).unwrap();
        let fence = original.source_admission().fence().unwrap();
        assert!(target.with_open_source_admission(|| ()).is_err());
        target.validate_lexical_issuer().unwrap();
        fence.reopen(&original).unwrap();
        target.with_open_source_admission(|| ()).unwrap();
    }

    #[test]
    fn uncertain_token_transaction_keeps_source_authority_and_target_resources_separately() {
        let mut session = PersistentSession::new(None, 1024);
        let original_lease = session.mint_isolated_scope_with_lease().unwrap();
        let original_scope = original_lease.scope();
        let original = original_lease.original_source().clone();
        let target = session.mint_isolated_scope_with_lease().unwrap();
        let target_scope = target.scope();
        let source_observation = Arc::downgrade(&original);
        let target_observation = Arc::downgrade(&target);
        drop(original_lease);
        session.reap_admission_leases();
        assert!(!session.scope_tree().is_live(original_scope));
        let close = std::cell::Cell::new(None);
        let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = original.with_source_compiler_transaction(
                tidepool_toolchain::artifacts::CompileWorkload::Foreground,
                crate::CompilerTransactionCancellation::new(),
                None,
                |settled| close.set(Some(settled)),
                |owner, _| -> () {
                    owner.admit(Some(target.clone())).unwrap();
                    panic!("admitted operation unwinds before returning");
                },
            );
        }));
        assert!(panic.is_err());
        assert_eq!(
            close.take(),
            Some(crate::CompilerTransactionClose::NotStarted)
        );
        drop(original);
        drop(target);
        session.reap_admission_leases();
        let source = source_observation.upgrade().unwrap();
        let retained_target = target_observation.upgrade().unwrap();
        assert!(!session.scope_tree().is_live(original_scope));
        assert!(session.scope_tree().is_live(target_scope));
        assert!(matches!(
            source.with_open_target(&retained_target, || ()),
            Err(super::super::SourceAdmissionError::Unconfirmed { .. })
        ));
        drop(retained_target);
        session.retire_scope(target_scope);
        assert!(target_observation.upgrade().is_none());
        drop(source);
        session.retire_scope(original_scope);
        assert!(source_observation.upgrade().is_none());
    }

    #[test]
    fn retired_inherited_source_cannot_reappear_through_its_open_shared_gate() {
        let mut session = PersistentSession::new(None, 1024);
        let parent = session.mint_notebook_scope_with_lease(None).unwrap();
        let child_scope = session.mint_scope(parent.scope()).unwrap();
        let child = session.adopt_initial_notebook_scope(child_scope).unwrap();
        let source = child.original_source().clone();
        let target = session.mint_isolated_scope_with_lease().unwrap();
        assert!(source
            .source_admission()
            .same_owner(parent.source_admission()));
        assert!(!Arc::ptr_eq(&source, parent.original_source()));
        source.with_open_target(&target, || ()).unwrap();
        session.retire_scope(child_scope);
        assert!(source.with_open_target(&target, || ()).is_err());
        parent
            .original_source()
            .with_open_target(&target, || ())
            .unwrap();
        assert!(session.adopt_initial_notebook_scope(child_scope).is_err());
        assert!(source.with_open_target(&target, || ()).is_err());
        parent
            .original_source()
            .with_open_target(&target, || ())
            .unwrap();
    }

    #[test]
    fn world_private_admission_requires_the_actual_transaction_original() {
        let root = tempfile::tempdir().unwrap();
        let lib =
            SessionLib::open(SessionId(984), root.path(), ModuleEnv::standalone_default()).unwrap();
        let mut session = PersistentSession::new(Some(lib), 1024 * 1024);
        let scope_a = session.mint_isolated_scope();
        let source_a = session.adopt_initial_notebook_scope(scope_a).unwrap();
        let scope_b = session.mint_isolated_scope();
        let source_b = session.adopt_initial_notebook_scope(scope_b).unwrap();
        let reference = super::super::GenerationArtifactReference::capture(b"unopened".to_vec());
        let scope_count = session.scope_tree().len();
        let settled = session
            .with_source_compiler_transaction(
                source_b.original_source().clone(),
                tidepool_toolchain::artifacts::CompileWorkload::Foreground,
                crate::CompilerTransactionCancellation::new(),
                None,
                |_| {},
                |session, _| {
                    let foreign = session.begin_world_private_execution(
                        scope_a,
                        &reference,
                        source_a.original_source(),
                    );
                    let matching = session.begin_world_private_execution(
                        scope_b,
                        &reference,
                        source_b.original_source(),
                    );
                    (foreign, matching)
                },
            )
            .unwrap()
            .into_outcome();
        assert_eq!(settled.close, crate::CompilerTransactionClose::NotStarted);
        assert!(matches!(
            settled.action.0,
            Err(SessionError::SourceAdmission(
                super::super::SourceAdmissionError::DifferentOriginalSource
            ))
        ));
        assert!(
            matches!(settled.action.1, Err(SessionError::MissingPublishedCompilerWorld(scope))
            if scope == scope_b)
        );
        assert_eq!(session.scope_tree().len(), scope_count);
    }

    #[test]
    fn owner_transfer_guard_preserves_refusal_and_fences_uncertain_or_unwinding_epochs() {
        for disposition in 0..3 {
            let mut session = PersistentSession::new(None, 1024);
            let scope = session.mint_isolated_scope_with_lease().unwrap();
            let owner = session.admission_owner().clone();
            let next = owner.epoch() + 1;
            // Exercise the actual guard used around durable commit. Unknown
            // and panic here are disposition injection, not physical IO loss.
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                owner.with_source_owner_transfer(next, |transition| match disposition {
                    0 => transition.refused(),
                    1 => (),
                    _ => panic!("injected owner commit unwind"),
                });
            }));
            assert_eq!(result.is_err(), disposition == 2);
            let mut enqueued = false;
            let admission = scope.with_open_source_admission(|| enqueued = true);
            assert_eq!(enqueued, disposition == 0);
            if disposition == 0 {
                admission.unwrap();
            } else {
                assert!(matches!(
                    admission,
                    Err(super::super::SourceAdmissionError::StaleSourceLease)
                ));
            }
            assert!(
                scope.source_admission().admit().is_ok(),
                "the raw gate remaining open must not substitute for the exact issuer epoch"
            );
        }
    }

    #[test]
    fn live_input_commitment_binds_native_payload_and_semantic_input_identity() {
        use ciborium::value::Value;
        let text = |value: &str| Value::Text(value.into());
        let witness = |payload: u8, shape: &str| {
            let mut structure = Vec::new();
            ciborium::into_writer(
                &Value::Array(vec![text("literal"), text("nat"), text(shape)]),
                &mut structure,
            )
            .unwrap();
            let mut bytes = Vec::new();
            // Structural codec evidence; this native payload is not executed.
            ciborium::into_writer(
                &Value::Array(vec![
                    text("TPCANONICALINPUTTYPE1"),
                    text("1"),
                    Value::Array(vec![
                        text("TPCHECKEDSIGNATURE2"),
                        text("activation-input"),
                        text("presentation"),
                        Value::Bytes(vec![payload]),
                        Value::Array(vec![]),
                    ]),
                    Value::Bytes(structure),
                    Value::Array(vec![]),
                ]),
                &mut bytes,
            )
            .unwrap();
            let encoded = bytes
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>();
            Arc::new(serde_json::from_value::<tidepool_toolchain::checked_cell::CanonicalInputTypeWitness>(serde_json::Value::String(encoded)).unwrap())
        };
        let original = witness(1, "1");
        let payload_changed = witness(2, "1");
        let semantic_changed = witness(1, "2");
        assert_eq!(original, payload_changed);
        assert_eq!(original.commitment(), payload_changed.commitment());
        assert_ne!(
            original.metadata_digest(),
            payload_changed.metadata_digest()
        );
        assert_ne!(original.commitment(), semantic_changed.commitment());
        let digest = |witness: Arc<tidepool_toolchain::checked_cell::CanonicalInputTypeWitness>| {
            let mut digest = blake3::Hasher::new();
            for bytes in [witness.metadata_digest(), witness.commitment()] {
                digest.update(&bytes);
            }
            *digest.finalize().as_bytes()
        };
        assert_ne!(digest(original.clone()), digest(payload_changed));
        assert_ne!(digest(original), digest(semantic_changed));
    }

    #[test]
    fn raw_interface_owner_follows_frozen_binding_without_checked_admission() {
        let root = tempfile::tempdir().unwrap();
        let lib =
            SessionLib::open(SessionId(988), root.path(), ModuleEnv::standalone_default()).unwrap();
        let mut session = PersistentSession::new(Some(lib), 1024 * 1024);
        let owner = session.mint_isolated_scope_with_lease().unwrap();
        let public = owner.scope();
        let (id, module) = native_source_action(&mut session, &owner, |session| {
            let mut value = crate::session::prepared::tests::rooted_publication_fixture(
                session, "captured", 910,
            );
            let identity = (value.id, value.module);
            value.value.identity.module = value.module.module_name();
            session.bind_in(public, value).unwrap();
            identity
        });
        let scratch = tempfile::tempdir().unwrap();
        let input = scratch.path().join("interface.hi");
        std::fs::write(&input, [1, 2, 3]).unwrap();
        // Fixture bytes test runtime custody. Production receives the opaque
        // stamped CheckedValueArtifact after matching the actual native delta.
        let bytes: Arc<[u8]> = std::fs::read(input).unwrap().into();
        let weak = Arc::downgrade(&bytes);
        session.retain_fixture_value_interface(module, bytes.clone());
        let captured_lease = session.retain_lexical_scope(public).unwrap();
        drop(bytes);
        drop(scratch);
        assert!(!root.path().join(module.relative_hi_path()).exists());
        let view = session.compile_view_in(public).unwrap();
        assert!(matches!(session.capture_value_interfaces(&view),
            Err(SessionError::MissingRetainedValueInterface(owner)) if owner == module));
        session.retire_scope(public);
        assert!(session.bindings().get(id).is_some());
        assert!(session.retained_value_interface(module).is_some());
        session.reap_admission_leases();
        // The captured scope still selects the original binding and type evidence.
        assert_eq!(
            session
                .resolve_in(captured_lease.scope(), "captured")
                .unwrap()
                .id,
            id
        );
        assert!(session.bindings().get(id).is_some());
        assert!(session.retained_value_interface(module).is_some());
        drop(captured_lease);
        session.reap_admission_leases();
        assert!(session.bindings().get(id).is_none());
        assert!(session.retained_value_interface(module).is_none());
        assert!(weak.upgrade().is_none());
        let lib =
            SessionLib::open(SessionId(989), root.path(), ModuleEnv::standalone_default()).unwrap();
        let restarted = PersistentSession::new(Some(lib), 1024 * 1024);
        let view = restarted.compile_view_in(ScopeId::ROOT).unwrap();
        assert!(restarted
            .capture_value_interfaces(&view)
            .unwrap()
            .is_empty());
    }

    fn bind_uncertified_value(
        session: &mut PersistentSession,
        placement: &Arc<RuntimeLexicalScopeLease>,
        name: &str,
        generation: u64,
    ) -> (tidepool_repr::SessionVarId, tidepool_repr::SessionModule) {
        native_source_action(session, placement, |session| {
            let mut value = crate::session::prepared::tests::rooted_publication_fixture(
                session, name, generation,
            );
            value.value.identity.module = value.module.module_name();
            let identity = (value.id, value.module);
            session.bind_in(placement.scope(), value).unwrap();
            identity
        })
    }

    #[test]
    fn checked_admission_refuses_disk_only_interface_for_live_value() {
        let root = tempfile::tempdir().unwrap();
        let lib =
            SessionLib::open(SessionId(987), root.path(), ModuleEnv::standalone_default()).unwrap();
        let mut session = PersistentSession::new(Some(lib), 1024 * 1024);
        let placement = session.mint_isolated_scope_with_lease().unwrap();
        let (_, module) = bind_uncertified_value(&mut session, &placement, "unregistered", 912);
        let path = root.path().join(module.relative_hi_path());
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, [9, 9, 9]).unwrap();
        let view = session.compile_view_in(placement.scope()).unwrap();
        assert!(matches!(session.capture_value_interfaces(&view),
            Err(SessionError::MissingRetainedValueInterface(owner)) if owner == module));
    }

    #[test]
    fn inspection_capture_refuses_uncertified_retained_and_legacy_inputs() {
        let root = tempfile::tempdir().unwrap();
        let lib =
            SessionLib::open(SessionId(985), root.path(), ModuleEnv::standalone_default()).unwrap();
        let mut session = PersistentSession::new(Some(lib), 1024 * 1024);
        let raw = session.mint_isolated_scope_with_lease().unwrap();
        let legacy = session.mint_isolated_scope_with_lease().unwrap();
        let (_, raw_module) = bind_uncertified_value(&mut session, &raw, "untrusted", 915);
        session.retain_fixture_value_interface(raw_module, Arc::from([1, 2, 3]));
        let (_, legacy_module) = bind_uncertified_value(&mut session, &legacy, "legacy", 916);
        session.mark_legacy_value_interface(legacy_module);
        assert!(session.retained_value_interface(raw_module).is_some());
        assert!(session.retained_value_interface(legacy_module).is_none());
        for (placement, module) in [(&raw, raw_module), (&legacy, legacy_module)] {
            let view = session.compile_view_in(placement.scope()).unwrap();
            assert_eq!(view.reachable_values(), &[module]);
            assert!(matches!(session.capture_value_interfaces(&view),
                Err(SessionError::MissingRetainedValueInterface(owner)) if owner == module));
        }
    }

    #[test]
    fn checked_admission_refuses_explicit_legacy_disk_origin() {
        let root = tempfile::tempdir().unwrap();
        let lib =
            SessionLib::open(SessionId(986), root.path(), ModuleEnv::standalone_default()).unwrap();
        let mut session = PersistentSession::new(Some(lib), 1024 * 1024);
        let placement = session.mint_isolated_scope_with_lease().unwrap();
        let (_, module) = bind_uncertified_value(&mut session, &placement, "ordinary", 914);
        session.mark_legacy_value_interface(module);
        let path = root.path().join(module.relative_hi_path());
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, [9, 8, 7]).unwrap();
        assert!(session.retained_checked_value_artifact(module).is_none());
        let view = session.compile_view_in(placement.scope()).unwrap();
        assert!(matches!(session.capture_value_interfaces(&view),
            Err(SessionError::MissingRetainedValueInterface(owner)) if owner == module));
    }

    #[test]
    fn long_settled_delta_release_is_iterative_and_preserves_older_consumers() {
        std::thread::Builder::new()
            .stack_size(64 * 1024)
            .spawn(|| {
                let mut interfaces = None;
                let bytes: Arc<[u8]> = Arc::from([1]);
                let mut retained = None;
                let mut oldest = None;
                for generation in 0..50_000 {
                    interfaces = Some(Arc::new(CheckedInterfaceDelta {
                        previous: interfaces,
                        interface: ValueInterfaceSnapshot {
                            module: tidepool_repr::SessionModule::val(Generation(generation)),
                            bytes: bytes.clone(),
                        },
                    }));
                    if generation == 0 {
                        oldest = Some(Arc::downgrade(interfaces.as_ref().unwrap()));
                    }
                    if generation == 25_000 {
                        retained = interfaces.clone();
                    }
                }
                let old_interface = oldest.unwrap();
                drop(interfaces);
                assert!(old_interface.upgrade().is_some());
                drop(retained);
                assert!(old_interface.upgrade().is_none());
                assert_eq!(Arc::strong_count(&bytes), 1);
            })
            .unwrap()
            .join()
            .unwrap();
    }

    #[test]
    fn settled_delta_release_handles_concurrent_last_readers_on_small_stacks() {
        let mut interfaces = None;
        let mut readers = Vec::new();
        let bytes: Arc<[u8]> = Arc::from([1]);
        for generation in 0..50_000 {
            interfaces = Some(Arc::new(CheckedInterfaceDelta {
                previous: interfaces,
                interface: ValueInterfaceSnapshot {
                    module: tidepool_repr::SessionModule::val(Generation(generation)),
                    bytes: bytes.clone(),
                },
            }));
            readers.push(interfaces.clone());
        }
        let old_interface = Arc::downgrade(readers[0].as_ref().unwrap());
        let barrier = Arc::new(std::sync::Barrier::new(2));
        let release_barrier = barrier.clone();
        let release = std::thread::Builder::new()
            .stack_size(64 * 1024)
            .spawn(move || {
                release_barrier.wait();
                drop(interfaces);
            })
            .unwrap();
        let readers = std::thread::Builder::new()
            .stack_size(64 * 1024)
            .spawn(move || {
                barrier.wait();
                for reader in readers.into_iter().rev() {
                    drop(reader);
                }
            })
            .unwrap();
        release.join().unwrap();
        readers.join().unwrap();
        assert!(old_interface.upgrade().is_none());
        assert_eq!(Arc::strong_count(&bytes), 1);
    }

    #[test]
    fn inspection_injection_keeps_exact_scope_without_sibling_inventory() {
        let root = tempfile::tempdir().unwrap();
        let lib =
            SessionLib::open(SessionId(994), root.path(), ModuleEnv::standalone_default()).unwrap();
        let mut session = PersistentSession::new(Some(lib), 1024 * 1024);
        let public = session.mint_isolated_scope_with_lease().unwrap();
        let private_scope = session.mint_detached_scope(public.scope()).unwrap();
        let private = session.prepared_lexical_scope_lease(private_scope).unwrap();
        let sibling = session.mint_isolated_scope_with_lease().unwrap();
        let (_, foreign_module) = bind_uncertified_value(&mut session, &sibling, "foreign", 918);
        let (_, setup_module) = bind_uncertified_value(&mut session, &private, "input", 919);
        let sibling_view = session.compile_view_in(sibling.scope()).unwrap();
        assert_eq!(sibling_view.reachable_values(), &[foreign_module]);
        let protected = session
            .compile_view_in(private_scope)
            .unwrap()
            .with_scoped_injection();
        assert_eq!(protected.injected_values(), protected.reachable_values());
        assert!(protected.injected_values().contains(&setup_module));
        assert!(!protected.injected_values().contains(&foreign_module));
        for module in protected.reachable_values() {
            session.retain_fixture_value_interface(*module, Arc::from([1, 2, 3]));
        }
        assert!(matches!(session.capture_value_interfaces(&protected),
            Err(SessionError::MissingRetainedValueInterface(owner)) if owner == setup_module));
    }

    #[test]
    fn cell_admission_reserves_the_lazy_machine_identity_once() {
        let root = tempfile::tempdir().unwrap();
        let lib =
            SessionLib::open(SessionId(986), root.path(), ModuleEnv::standalone_default()).unwrap();
        let mut session = PersistentSession::new(Some(lib), 1024 * 1024);
        let first = session.mint_isolated_scope_with_lease().unwrap();
        let second = session.mint_isolated_scope_with_lease().unwrap();
        assert_eq!(
            session
                .public_visibility_snapshot_in(first.scope())
                .unwrap()
                .machine_incarnation,
            None
        );
        session.reserve_admitted_machine_incarnation(None).unwrap();
        let incarnation = session
            .public_visibility_snapshot_in(first.scope())
            .unwrap()
            .machine_incarnation;
        assert!(incarnation.is_some());
        session.reserve_admitted_machine_incarnation(None).unwrap();
        assert_eq!(
            session
                .public_visibility_snapshot_in(second.scope())
                .unwrap()
                .machine_incarnation,
            incarnation
        );
        assert!(session.prepared_mut().is_none());
        native_source_action(&mut session, &first, |session| {
            let _value = crate::session::prepared::tests::rooted_publication_fixture(
                session,
                "bootstrapRoot",
                704,
            );
            assert_eq!(
                session
                    .public_visibility_snapshot_in(first.scope())
                    .unwrap()
                    .machine_incarnation,
                incarnation
            );
            assert_eq!(
                session
                    .public_visibility_snapshot_in(second.scope())
                    .unwrap()
                    .machine_incarnation,
                incarnation
            );
        });
    }

    #[test]
    fn durable_owner_transfer_fences_offers_and_staged_tickets_without_retiring_scopes() {
        use crate::session::{
            ExecutionPublication, PublicManifestCommit, PublicationDecision, PublicationPhase,
            RecoveryPublicOwner,
        };
        tidepool_testing::eval_harness::require_extract();
        let effects = tidepool_testing::effect_surface::TestEffectSurface::minimal(&[]).unwrap();
        let recipe = crate::session::world_cell_test_support::InputRecipe::capture(
            effects.preamble().to_owned(),
            effects.row().to_owned(),
            effects.include_paths().to_vec(),
        );
        let specification = crate::session::world_cell_test_support::fixture_cell_recipe(
            &recipe,
            "",
            &crate::session::SourceImports::new(),
        );
        let root = tempfile::tempdir().unwrap();
        let recovery = crate::session::recovery_test_fixture::RecoveryFixture::create(root.path());
        let mut lib = SessionLib::open(
            SessionId(987),
            root.path().join("compiler"),
            ModuleEnv::standalone_default(),
        )
        .unwrap();
        tidepool_testing::with_settlement(|settlement| recovery.attach_root(&mut lib, settlement))
            .unwrap();
        let mut session = PersistentSession::new(Some(lib), 1024 * 1024);
        let public = session.mint_scope(ScopeId::ROOT).unwrap();
        let owner = RecoveryPublicOwner::new(
            &tidepool_repr::ActorPath::parse("root/owner-transfer").unwrap(),
            1,
        )
        .unwrap();
        assert!(matches!(
            session
                .initialize_durable_public_scope(owner.clone(), public)
                .unwrap(),
            PublicManifestCommit::Durable
        ));
        let source = session.adopt_initial_notebook_scope(public).unwrap();
        let private = crate::session::world_cell_test_support::begin_state_fixture_execution(
            &mut session,
            &source,
            &recipe,
        );
        let cell = crate::session::world_cell_test_support::plan_state_fixture_specification_for(
            &mut session,
            private.clone(),
            specification.clone(),
        )
        .unwrap();
        let intent = session.freeze_private_execution(&private).unwrap();
        let ExecutionPublication::Bindings(base) = session
            .restage_execution_publication(owner.clone(), intent.clone())
            .unwrap()
        else {
            unreachable!()
        };
        let ticket = base.stage().unwrap();
        let next = session.prepare_execution_admission_epoch_advance().unwrap();
        session.invalidate_execution_admissions_after_owner_transfer(next);
        assert!(!cell.belongs_to(&session));
        assert!(matches!(
            cell.compiler_preparation_source().validate_source_issuer(),
            Err(super::super::SourceAdmissionError::StaleSourceLease)
        ));
        assert!(matches!(
            session.freeze_private_execution(&private),
            Err(SessionError::TransitionRefused(
                crate::session::SessionTransitionReason::OwnerChanged
            ))
        ));
        assert!(matches!(
            session.restage_execution_publication(owner.clone(), intent),
            Err(SessionError::StaleStagedDeclaration)
        ));
        let decision = PublicationDecision::new();
        assert!(matches!(
            session.attempt_public_manifest(ticket, &decision).unwrap(),
            crate::session::PublicationAttempt::Settled(PublicManifestCommit::Refused { .. })
        ));
        assert_eq!(decision.phase(), PublicationPhase::Running);
        assert!(session.scope_tree().is_live(private.private_scope()));
        let fresh_source = session.retain_lexical_scope(public).unwrap();
        let fresh = crate::session::world_cell_test_support::begin_state_fixture_execution(
            &mut session,
            &fresh_source,
            &recipe,
        );
        let current =
            crate::session::world_cell_test_support::plan_state_fixture_specification_for(
                &mut session,
                fresh,
                specification,
            )
            .unwrap();
        assert!(current.belongs_to(&session));
        assert_ne!(cell.digest(), current.digest());
        let old_scope = private.private_scope();
        drop(cell);
        drop(private);
        session.reap_admission_leases();
        assert!(!session.scope_tree().is_live(old_scope));
    }

    #[test]
    fn interface_snapshots_share_bytes_and_hash_only_the_new_delta() {
        const BYTES: usize = 64 * 1024;
        for baseline_count in [0, 100] {
            for count in [1, 10, 100] {
                let baseline = (0..baseline_count)
                    .map(|index| ValueInterfaceSnapshot {
                        module: tidepool_repr::SessionModule::val(Generation(index + 1)),
                        bytes: Arc::from(vec![index as u8; BYTES]),
                    })
                    .collect::<Vec<_>>();
                let (mut snapshot, mut index) = CheckedInterfaces::base(&baseline);
                let original = snapshot.clone();
                let mut deltas = Vec::new();
                for offset in 0..count {
                    let bytes: Arc<[u8]> = Arc::from(vec![offset as u8; BYTES]);
                    let module =
                        tidepool_repr::SessionModule::val(Generation(baseline_count + offset + 1));
                    let digest = snapshot.interface_digest(&bytes);
                    assert!(index.insert(module.gen.0, digest).is_none());
                    snapshot = snapshot.append(
                        ValueInterfaceSnapshot {
                            module,
                            bytes: bytes.clone(),
                        },
                        digest,
                    );
                    deltas.push(bytes);
                }
                assert_eq!(original.iter().count(), baseline_count as usize);
                let actual = snapshot.iter().collect::<Vec<_>>();
                assert_eq!(actual.len(), (baseline_count + count) as usize);
                for (expected, current) in baseline.iter().zip(&actual) {
                    assert!(Arc::ptr_eq(&expected.bytes, &current.bytes));
                }
                for (expected, current) in deltas
                    .iter()
                    .zip(actual.iter().skip(baseline_count as usize))
                {
                    assert!(Arc::ptr_eq(expected, &current.bytes));
                }
                let hashed = snapshot
                    .bytes_hashed
                    .load(std::sync::atomic::Ordering::Relaxed);
                assert_eq!(hashed, (baseline_count + count) as usize * BYTES);
                assert_ne!(original.commitment, snapshot.commitment);
                eprintln!("prefix interfaces baseline={baseline_count} items={count} bytes_copied=0 bytes_hashed={hashed} delta_nodes={count}");
            }
        }
    }

    #[test]
    fn latest_snapshot_lease_keeps_shadowed_native_roots_without_accumulating_scopes() {
        for count in [1, 10, 100] {
            let root = tempfile::tempdir().unwrap();
            let lib =
                SessionLib::open(SessionId(989), root.path(), ModuleEnv::standalone_default())
                    .unwrap();
            let mut session = PersistentSession::new(Some(lib), 1024 * 1024);
            let source = session.mint_isolated_scope_with_lease().unwrap();
            let mut latest = None;
            let mut older_reader = None;
            let mut ids = Vec::new();
            for offset in 0..count {
                let (id, _) =
                    bind_uncertified_value(&mut session, &source, "shadowed", 800 + offset);
                ids.push(id);
                latest = Some(session.retain_lexical_scope(source.scope()).unwrap());
                if offset == 0 && count > 1 {
                    older_reader = latest.clone();
                }
                session.reap_admission_leases();
                assert!(session.scope_tree().len() <= 4);
                assert!(session.bindings().lease_count(ids[0]) <= 2);
            }
            // An outstanding old compilation/cancellation owner retains only
            // its exact snapshot. Dropping it releases that share normally.
            drop(older_reader);
            session.reap_admission_leases();
            assert_eq!(session.scope_tree().len(), 3);
            assert_eq!(session.bindings().lease_count(ids[0]), 1);
            let latest = latest.unwrap();
            let child = session.mint_scope_from_lease(&latest).unwrap();
            session.retire_scope(source.scope());
            // A borrowed capture keeps its roots but cannot issue another
            // child once the source it depends on has retired.
            assert!(matches!(
                session.mint_scope_from_lease(&latest),
                Err(SessionError::SourceAdmission(
                    super::super::SourceAdmissionError::StaleSourceLease
                ))
            ));
            for id in &ids {
                assert!(session.bindings().get(*id).is_some());
            }
            drop(latest);
            session.reap_admission_leases();
            for id in &ids {
                assert!(session.bindings().get(*id).is_some());
            }
            session.retire_scope(child);
            assert!(session.bindings().is_empty());
            assert_eq!(session.scope_tree().len(), 1);
            eprintln!("prefix lexical owners items={count} steady_scopes=3 max_scopes=4 final_scopes=1 final_live_bindings=0");
        }
    }

    #[test]
    fn lexical_scope_lease_survives_owner_retirement_and_releases_after_child() {
        let root = tempfile::tempdir().unwrap();
        let lib =
            SessionLib::open(SessionId(988), root.path(), ModuleEnv::standalone_default()).unwrap();
        let mut session = PersistentSession::new(Some(lib), 1024 * 1024);
        let source = session.mint_isolated_scope_with_lease().unwrap();
        let (id, _) = bind_uncertified_value(&mut session, &source, "capturedRoot", 702);
        // A checkpoint owns a frozen environment independently of its
        // issuing notebook and the token that granted access to it.
        let captured = session.capture_checkpoint_scope(source.scope()).unwrap();
        let admitted = captured.retained_capsule().clone();
        let mut disposal = captured.into_disposal();
        session.retire_scope(source.scope());
        session.retire_checkpoint_scope(&mut disposal).unwrap();
        session.reap_admission_leases();
        assert!(session.scope_tree().is_live(admitted.scope()));
        let child = session.mint_scope_from_lease(&admitted).unwrap();
        assert_eq!(session.resolve_in(child, "capturedRoot").unwrap().id, id);
        let retained = admitted.scope();
        drop(admitted);
        session.reap_admission_leases();
        assert!(!session.scope_tree().is_live(retained));
        assert_eq!(session.resolve_in(child, "capturedRoot").unwrap().id, id);
        session.retire_scope(child);
        assert!(session.bindings().get(id).is_none());
    }

    #[test]
    fn lexical_placement_validation_fences_foreign_scope_epoch_and_retirement() {
        let root = tempfile::tempdir().unwrap();
        let make_session = || {
            PersistentSession::new(
                Some(
                    SessionLib::open(SessionId(997), root.path(), ModuleEnv::standalone_default())
                        .unwrap(),
                ),
                1024 * 1024,
            )
        };
        let mut first = make_session();
        let mut second = make_session();
        let source = first.mint_isolated_scope_with_lease().unwrap();
        let other = second.mint_isolated_scope_with_lease().unwrap();
        let lease = first.retain_lexical_scope(source.scope()).unwrap();
        let foreign = second.retain_lexical_scope(other.scope()).unwrap();
        assert_eq!(lease.scope(), foreign.scope());
        first
            .validate_lexical_scope_lease(lease.scope(), &lease)
            .unwrap();
        assert!(matches!(
            second.validate_lexical_scope_lease(lease.scope(), &lease),
            Err(SessionError::StaleStagedDeclaration)
        ));
        assert!(matches!(
            first.validate_lexical_scope_lease(source.scope(), &lease),
            Err(SessionError::StaleStagedDeclaration)
        ));
        let next = first.prepare_execution_admission_epoch_advance().unwrap();
        first.invalidate_execution_admissions_after_owner_transfer(next);
        assert!(matches!(
            first.validate_lexical_scope_lease(lease.scope(), &lease),
            Err(SessionError::StaleStagedDeclaration)
        ));
        let scopes_before = first.scope_tree().len();
        assert!(matches!(
            first.mint_scope_from_lease(&lease),
            Err(SessionError::StaleStagedDeclaration)
        ));
        assert_eq!(first.scope_tree().len(), scopes_before);
        // The old scope still holds its values, but a new capture cannot
        // refresh a prerequisite issued before the owner transfer.
        assert!(first.scope_tree().is_live(lease.scope()));
        assert!(matches!(
            first.retain_lexical_scope(lease.scope()),
            Err(SessionError::SourceAdmission(
                super::super::SourceAdmissionError::StaleSourceLease
            ))
        ));
        first.reap_admission_leases();
        assert_eq!(first.scope_tree().len(), scopes_before);
        let fresh = first.mint_isolated_scope_with_lease().unwrap();
        first
            .validate_lexical_scope_lease(fresh.scope(), &fresh)
            .unwrap();
        first.retire_scope(fresh.scope());
        assert!(matches!(
            first.validate_lexical_scope_lease(fresh.scope(), &fresh),
            Err(SessionError::DeadScope(_))
        ));
    }

    #[test]
    fn admission_owner_fences_same_library_and_scope_counters() {
        let root = tempfile::tempdir().unwrap();
        let make_session = || {
            PersistentSession::new(
                Some(
                    SessionLib::open(SessionId(983), root.path(), ModuleEnv::standalone_default())
                        .unwrap(),
                ),
                1024 * 1024,
            )
        };
        let mut first = make_session();
        let mut second = make_session();
        let first_scope = first.mint_isolated_scope_with_lease().unwrap();
        let second_scope = second.mint_isolated_scope_with_lease().unwrap();
        assert_eq!(first_scope.scope(), second_scope.scope());
        assert_eq!(first.lib().session_id(), second.lib().session_id());
        first
            .validate_lexical_scope_lease(first_scope.scope(), &first_scope)
            .unwrap();
        second
            .validate_lexical_scope_lease(second_scope.scope(), &second_scope)
            .unwrap();
        assert!(second
            .validate_lexical_scope_lease(second_scope.scope(), &first_scope)
            .is_err());
        assert!(first
            .validate_lexical_scope_lease(first_scope.scope(), &second_scope)
            .is_err());
    }
}

#[cfg(test)]
mod checkpoint_capture_lock_tests {
    use super::*;

    fn wait_until(description: &str, mut ready: impl FnMut() -> bool) {
        let limit = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !ready() {
            assert!(std::time::Instant::now() < limit, "{description}");
            std::thread::yield_now();
        }
    }

    #[test]
    fn checkpoint_snapshot_survives_parent_retirement_and_preserves_external_refusal() {
        let mut session = PersistentSession::new(None, 1024);
        let external_scope = session.mint_detached_scope(ScopeId::ROOT).unwrap();
        let external = session
            .prepared_lexical_scope_lease(external_scope)
            .unwrap();
        let parent_scope = session.mint_detached_scope(ScopeId::ROOT).unwrap();
        let parent = session
            .prepared_lexical_scope_lease_with_source(parent_scope, Some(external.clone()))
            .unwrap();
        let captured = session.capture_checkpoint_scope(parent_scope).unwrap();
        let capsule = captured.retained_capsule().clone();
        assert_eq!(capsule.prerequisites().len(), 1);
        assert!(Arc::ptr_eq(&capsule.prerequisites()[0], &external));
        assert!(!capsule
            .source_admission()
            .same_owner(parent.source_admission()));
        assert!(capsule
            .source_admission()
            .depends_on(external.source_admission()));
        session.retire_scope(parent_scope);
        capsule.validate_lexical_issuer().unwrap();
        capsule.original_source().validate_source_issuer().unwrap();
        let child = session.mint_scope_from_lease(&capsule).unwrap();
        assert!(session.scope_tree().is_live(child));
        let mut disposal = captured.into_disposal();
        session.retire_checkpoint_scope(&mut disposal).unwrap();
        session.retire_scope(external_scope);
        assert!(capsule.validate_lexical_issuer().is_err());
        assert!(capsule.original_source().validate_source_issuer().is_err());
        assert!(session.mint_scope_from_lease(&capsule).is_err());
        session.retire_scope(child);
        drop(capsule);
        drop(parent);
        drop(external);
        session.reap_admission_leases();
    }

    #[test]
    fn initial_notebook_adoption_refuses_stale_unleased_capture_without_refresh() {
        let mut session = PersistentSession::new(None, 1024);
        let captured = session.capture_checkpoint_scope(ScopeId::ROOT).unwrap();
        let capsule = captured.retained_capsule().clone();
        let child = session.mint_scope_from_lease(&capsule).unwrap();
        let owner = session.admission_owner().clone();
        let gate = owner.lexical_leases.lock()[&child].source_admission.clone();
        session.invalidate_execution_admissions_after_owner_transfer(1);
        assert!(session.scope_tree().is_live(child));
        assert!(matches!(
            session.adopt_initial_notebook_scope_with_source(child, None),
            Err(SessionError::SourceAdmission(
                super::super::SourceAdmissionError::StaleSourceLease
            ))
        ));
        {
            let records = owner.lexical_leases.lock();
            let record = &records[&child];
            assert_eq!(record.owner_epoch, 0);
            assert!(record.lease.is_none());
            assert!(record.source_admission.same_owner(&gate));
        }
        let fresh = session.mint_detached_scope(ScopeId::ROOT).unwrap();
        let adopted = session
            .adopt_initial_notebook_scope_with_source(fresh, None)
            .unwrap();
        assert_eq!(adopted.scope(), fresh);
        adopted.validate_lexical_issuer().unwrap();
        session.retire_scope(child);
        session.retire_scope(fresh);
        // The old disposal remains stale; retirement cannot refresh its stamp.
        let mut disposal = captured.into_disposal();
        assert!(session.retire_checkpoint_scope(&mut disposal).is_err());
    }

    #[test]
    fn checkpoint_snapshot_refuses_closed_original_only_external_source() {
        let mut session = PersistentSession::new(None, 1024);
        let external_scope = session.mint_detached_scope(ScopeId::ROOT).unwrap();
        let external = session
            .prepared_lexical_scope_lease(external_scope)
            .unwrap();
        let parent_scope = session.mint_detached_scope(ScopeId::ROOT).unwrap();
        let parent = session
            .with_source_compiler_transaction(
                external.original_source().clone(),
                tidepool_toolchain::artifacts::CompileWorkload::Foreground,
                crate::CompilerTransactionCancellation::new(),
                None,
                |_| {},
                |session, _| session.prepared_lexical_scope_lease(parent_scope),
            )
            .unwrap()
            .into_outcome()
            .action
            .unwrap();
        assert!(!parent
            .source_admission()
            .depends_on(external.source_admission()));
        assert!(parent
            .original_source()
            .prerequisites
            .iter()
            .any(|source| Arc::ptr_eq(source, external.original_source())));
        let _proof = external
            .source_admission()
            .fence_if_idle()
            .unwrap()
            .retire(super::super::NotebookGenerationId::INITIAL.next().unwrap())
            .unwrap_or_else(|(_, error)| panic!("{error:?}"));
        let before = session.scope_tree().len();
        assert!(matches!(
            session.capture_checkpoint_scope(parent_scope),
            Err(SessionError::SourceAdmission(
                super::super::SourceAdmissionError::Closed { .. }
            ))
        ));
        assert_eq!(session.scope_tree().len(), before);
        assert!(session.scope_tree().is_live(parent_scope));
        session.retire_scope(parent_scope);
        session.retire_scope(external_scope);
    }

    #[test]
    fn checkpoint_snapshot_refuses_retired_parent_source_without_new_custody() {
        let mut session = PersistentSession::new(None, 1024);
        let parent_scope = session.mint_detached_scope(ScopeId::ROOT).unwrap();
        let parent = session.prepared_lexical_scope_lease(parent_scope).unwrap();
        let _proof = parent
            .source_admission()
            .fence_if_idle()
            .unwrap()
            .retire(super::super::NotebookGenerationId::INITIAL.next().unwrap())
            .unwrap_or_else(|(_, error)| panic!("{error:?}"));
        let before = session.scope_tree().len();
        assert!(matches!(
            session.capture_checkpoint_scope(parent_scope),
            Err(SessionError::SourceAdmission(
                super::super::SourceAdmissionError::Closed { .. }
            ))
        ));
        assert_eq!(session.scope_tree().len(), before);
        assert!(session.scope_tree().is_live(parent_scope));
        session.retire_scope(parent_scope);
    }

    #[test]
    fn checkpoint_capture_admits_waiting_source_writer_before_capsule_validation() {
        let mut session = PersistentSession::new(None, 1024);
        let owner = session.admission_owner().clone();
        // Inheritance needs this existing mutex after capture acquires its read
        // guard. This gates the real issuer without a synthetic capture hook.
        let custody = owner.lexical_leases.lock();
        let (captured_tx, captured_rx) = std::sync::mpsc::channel();
        let capture = std::thread::spawn(move || {
            let captured = session.capture_checkpoint_scope(ScopeId::ROOT);
            captured_tx.send(()).unwrap();
            (session, captured)
        });
        wait_until("capture must own its initial source read", || {
            owner.source_issuance.try_write().is_none()
        });
        let writer_owner = owner.clone();
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let writer = std::thread::spawn(move || {
            let _write = writer_owner.source_issuance.write();
            entered_tx.send(()).unwrap();
            release_rx
                .recv_timeout(std::time::Duration::from_secs(5))
                .unwrap();
        });
        // A read is otherwise compatible with capture's read. Its refusal
        // establishes that the writer is queued before inheritance resumes.
        wait_until("source writer must be queued", || {
            owner.source_issuance.try_read().is_none()
        });
        drop(custody);
        entered_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("capture releases its first read before canonical capsule validation");
        release_tx.send(()).unwrap();
        writer.join().unwrap();
        captured_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("capture completes after the writer");
        let (mut session, captured) = capture.join().unwrap();
        let mut disposal = captured.unwrap().into_disposal();
        let receipt = session.retire_checkpoint_scope(&mut disposal).unwrap();
        assert_eq!(receipt.scopes_retired, 1);
        session.reap_admission_leases();
    }
}
