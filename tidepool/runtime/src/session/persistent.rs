//! Persistent prepared-STG session state shared by resident consumers.
//!
//! A session owns one prepared machine, accumulated constructor metadata,
//! persistent declarations and bindings, scoped bindings, and parked continuations.
//! Suspension is threadless: a continuation is rooted as data and a later
//! entry may resume it from a fresh evaluation thread.

#[cfg(test)]
use std::collections::BTreeMap;
use std::collections::HashMap;
use std::io::Write;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

use tidepool_codegen::binding_table::{
    BindingEntry, BindingScopeWitness, BindingTable, BindingTipId, SourceLeaseKey, SourceLeaseKeys,
};
use tidepool_codegen::machine::{CancelHandle, MachineDisposition};
#[cfg(test)]
use tidepool_codegen::prepared_program::SourceInstanceLease;
use tidepool_codegen::prepared_program::{
    ImageRegistry, NativeInstanceLease, Parcel, ProgramId, ResidencyCounts,
};
use tidepool_codegen::scope::{ScopeId, ScopeTree};
use tidepool_codegen::suspension::{ContinuationId, RealmId, ValueHandle};
use tidepool_effect::{EffectRunPolicy, LivePayloadPolicy};
use tidepool_repr::{DataCon, DataConTable, Generation, SessionModule, SessionVarId};

use tidepool_codegen::binding_table::BoundValue;
use tidepool_repr::execution_schema::{PreparedProgram, SymbolIdentity};

use super::binding_table::{BindRecord, BindingIndex};
use super::prepared::{PreparedEngine, PreparedRuntimeError};
use super::resident::NativeSourceCustody;
use super::{
    DeclarationCandidateRender, ExactExportError, ExactExportSurface, PublicManifestBase,
    PublicManifestCommit, PublicationDecision, RecoveryPublicOwner, SessionCompileView,
    SessionError, SessionLib, SourceImports, StagedPublicManifest,
};

#[cfg(test)]
#[path = "package_runtime_tests.rs"]
mod package_runtime_tests;

/// Render the unqualified imports for the exact names visible from each live
/// value interface. A generated `Val.G` module can export helpers that have
/// not entered the binding table yet, so importing the module wholesale would
/// publish those helpers through later declaration modules.
/// [`PersistentSession::declaration_staging_context_in`]'s result: the
/// persistent imports a candidate compiles against, the value-interface
/// import specs its render pulls in, and the live-value environment (var id,
/// module name) a later adopt must still match.
type DeclarationStagingContext = (SourceImports, Vec<String>, Vec<(SessionVarId, String)>);

pub(super) struct PrivateHostBindingCommit {
    pub(super) snapshot: Arc<tidepool_codegen::binding_table::BindingScopeSnapshot>,
    pub(super) rollback: PrivateHostBindingRollback,
}

pub(super) struct PrivateHostBindingRollback {
    pub(super) stamp: super::OwnerStamp,
    pub(super) scope: ScopeId,
    pub(super) binding: SessionVarId,
    pub(super) epoch: u64,
}

/// Only a validated checked turn or private host mount may carry a compiler
/// association over native source registration. Ordinary and deferred startup
/// installations own the source delta alone.
pub(crate) struct NativeTurnRegistration {
    sources: tidepool_codegen::binding_table::SourceScopeAdmission,
    world: Option<NativeWorldRollback>,
}

enum NativeWorldRollback {
    /// The checked install must be visible to queries during evaluation.
    Checked {
        installed: Arc<super::inspection::InspectionWorldAssociation>,
        before: Arc<tidepool_codegen::binding_table::BindingScopeSnapshot>,
    },
    /// A private carrier publishes its association only with the binding.
    /// Until then the original association must still occupy the slot.
    PrivateHost {
        original: Arc<super::inspection::InspectionWorldAssociation>,
        installed_key: CompileViewKey,
    },
}

impl std::fmt::Debug for NativeTurnRegistration {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NativeTurnRegistration")
            .field("sources", &self.sources)
            .finish_non_exhaustive()
    }
}

impl NativeTurnRegistration {
    pub(super) fn is_empty(&self) -> bool {
        self.sources.is_empty()
    }

    #[cfg(test)]
    pub(super) fn selected_keys(&self) -> SourceLeaseKeys {
        self.sources.selected_keys()
    }

    pub(super) fn stage_private_host(
        &mut self,
        session: &PersistentSession,
        original: &Arc<super::inspection::InspectionWorldAssociation>,
    ) {
        if !self.is_empty() {
            self.world = session
                .compile_view_key_in(original.base.scope)
                .map(|installed_key| NativeWorldRollback::PrivateHost {
                    original: original.clone(),
                    installed_key,
                });
        }
    }
}

/// One successful native installation and its exact source contribution.
pub(crate) struct InstalledCertifiedTurn {
    program: ProgramId,
    registration: NativeTurnRegistration,
    native_sources: NativeSourceCustody,
    binding_snapshot: Arc<tidepool_codegen::binding_table::BindingScopeSnapshot>,
}

impl InstalledCertifiedTurn {
    pub(super) fn associate_checked(
        mut self,
        session: &mut PersistentSession,
        before: &Arc<super::inspection::InspectionWorldAssociation>,
    ) -> Self {
        let updated = session.update_native_world(before, self.binding_snapshot.clone());
        if !self.registration.is_empty() {
            self.registration.world = updated.map(|installed| NativeWorldRollback::Checked {
                installed,
                before: before.base.binding_snapshot.clone(),
            });
        }
        self
    }

    pub(crate) fn into_parts(self) -> (ProgramId, NativeTurnRegistration, NativeSourceCustody) {
        (self.program, self.registration, self.native_sources)
    }
}

/// Observe existing binding provenance without inferring executable authority
/// from missing metadata. A missing binding remains a distinct result.
pub(super) enum BindingRuntimeOrigin<'a> {
    Program(&'a Arc<super::resident::ProgramProvenance>),
    WithoutProgramProvenance,
}

pub(crate) struct ResolvedNativeTurn {
    instantiation: super::prepared::NativeInstantiation,
    sources: super::prepared::NativeInstallationSources,
    inputs: ResolvedNativeInputs,
    snapshot: tidepool_codegen::binding_table::BindingScopeSnapshot,
}

enum ResolvedNativeInputs {
    Scoped {
        inputs: super::admission::ScopedResolvedInputs,
        item: tidepool_toolchain::checked_cell::ExactCheckedItem,
        admission_digest: [u8; 32],
    },
    Closed,
}

impl ResolvedNativeTurn {
    pub(super) fn shares_plan(&self, plan: &Arc<super::prepared::NativeInstantiationPlan>) -> bool {
        self.instantiation.shares_plan(plan)
    }

    pub(super) fn retained_provenance(
        &self,
    ) -> impl Iterator<Item = &Arc<super::resident::ProgramProvenance>> {
        self.instantiation.retained_values().map(|value| {
            value
                .value()
                .provenance()
                .expect("scoped native resolution retained actual provenance")
        })
    }
}

impl super::recovery::RecoveryPublicSourceInstance {
    // The leading fields in the durable key sort like the live SourceLeaseKey
    // within a machine. Multiple binding claims at one coordinate are compared
    // independently, so a stale claim never hides the actual live binding.
    fn coordinate(&self) -> (u64, u32, u32) {
        (self.machine_incarnation, self.instance, self.value)
    }
}

impl super::recovery::RecoveryNativeBinding {
    fn matches_lease(&self, lease: &NativeInstanceLease) -> bool {
        let (code_id, binder) = match (self, lease) {
            (
                Self::Home {
                    code_id,
                    original_ordinal,
                    certificate,
                    binder,
                },
                NativeInstanceLease::Home(home),
            ) if *original_ordinal == home.original_ordinal()
                && *certificate == home.binder().certificate =>
            {
                (code_id, binder)
            }
            (Self::Package { code_id, binder }, NativeInstanceLease::Package(_)) => {
                (code_id, binder)
            }
            _ => return false,
        };
        let identity = lease.export();
        code_id == lease.binding_key().as_bytes()
            && binder.unit == identity.unit
            && binder.module == identity.module
            && binder.namespace == identity.namespace
            && binder.occurrence == identity.occurrence
            && binder.record_parent == identity.record_parent
    }

    fn from_lease(lease: &NativeInstanceLease) -> Self {
        let identity = lease.export();
        let binder = super::recovery::RecoverySourceIdentity {
            unit: identity.unit.clone(),
            module: identity.module.clone(),
            namespace: identity.namespace.clone(),
            occurrence: identity.occurrence.clone(),
            record_parent: identity.record_parent.clone(),
        };
        let code_id = *lease.binding_key().as_bytes();
        match lease {
            NativeInstanceLease::Home(home) => Self::Home {
                code_id,
                original_ordinal: home.original_ordinal(),
                certificate: home.binder().certificate,
                binder,
            },
            NativeInstanceLease::Package(_) => Self::Package { code_id, binder },
        }
    }
}

impl PersistentSession {
    pub(super) fn binding_runtime_origin(
        &self,
        id: SessionVarId,
    ) -> Option<BindingRuntimeOrigin<'_>> {
        self.bindings.get(id)?;
        Some(match self.binding_provenance.get(&id.raw()) {
            Some(provenance) => BindingRuntimeOrigin::Program(provenance),
            None => BindingRuntimeOrigin::WithoutProgramProvenance,
        })
    }

    pub(super) fn binding_provenance(
        &self,
        id: u64,
    ) -> Option<&Arc<super::resident::ProgramProvenance>> {
        match self.binding_runtime_origin(SessionVarId::from_extract(id))? {
            BindingRuntimeOrigin::Program(provenance) => Some(provenance),
            BindingRuntimeOrigin::WithoutProgramProvenance => None,
        }
    }

    pub(super) fn record_binding_provenance(
        &mut self,
        id: u64,
        provenance: Arc<super::resident::ProgramProvenance>,
    ) {
        assert!(
            self.bindings.get(SessionVarId::from_extract(id)).is_some(),
            "provenance accompanies an installed binding"
        );
        self.binding_provenance.insert(id, provenance);
    }

    pub(super) fn prune_binding_provenance(&mut self) {
        self.binding_provenance
            .retain(|id, _| self.bindings.get(SessionVarId::from_extract(*id)).is_some());
    }

    #[cfg(test)]
    pub(super) fn binding_provenance_is_empty(&self) -> bool {
        self.binding_provenance.is_empty()
    }
}

fn value_import_specs(entries: impl IntoIterator<Item = (String, SessionModule)>) -> Vec<String> {
    let mut grouped = Vec::<(SessionModule, Vec<String>)>::new();
    for (name, module) in entries {
        if let Some((_, names)) = grouped.iter_mut().find(|(key, _)| *key == module) {
            names.push(name);
        } else {
            grouped.push((module, vec![name]));
        }
    }
    grouped.sort_by_key(|(module, _)| module.module_name());
    grouped
        .into_iter()
        .map(|(module, mut names)| {
            names.sort();
            names.dedup();
            format!("{} ({})", module.module_name(), names.join(", "))
        })
        .collect()
}

// Cross-thread owned handle for one completed bind root. The root never moves
// independently: it remains inside the session while that session is stowed,
// and is taken only after the session returns to its owning thread.
// ---------------------------------------------------------------------------
// The shared session core
// ---------------------------------------------------------------------------

/// The original published surface authorizes one actor's native bootstrap.
/// This affine seal is consumed before interactive readiness; it cannot be
/// reconstructed from a scope identifier after bootstrap mutations.
pub struct DurablePublicBootstrap {
    admission_owner: Arc<super::admission::RuntimeAdmissionOwner>,
    admission_epoch: u64,
    session: super::SessionId,
    owner: RecoveryPublicOwner,
    initial: super::PublicVisibilitySnapshot,
    surface: super::RecoveryPublicOwnerState,
    context: Option<Arc<tidepool_toolchain::declaration_join::ExactDeclarationContext>>,
}

impl DurablePublicBootstrap {
    pub(super) fn owner(&self) -> &RecoveryPublicOwner {
        &self.owner
    }
}

/// Complete checked binding publication prepared by this session owner.
/// Fields stay private so a caller cannot replace its entries, row or epoch.
pub(super) struct PreparedCheckedBindings {
    scope: ScopeId,
    entries: Vec<BindingEntry>,
    stage: super::resident::CheckedCaptureStage,
    epoch: u64,
    provenance: Arc<super::resident::ProgramProvenance>,
}

static_assertions::assert_not_impl_any!(PreparedCheckedBindings: Clone, Copy);

/// The exact checked interface prepared before a host value enters the heap.
/// Dropping an uncommitted token reaps only the file this staging operation created.
pub(super) struct StagedCheckedValueInterface {
    interface: Arc<tidepool_toolchain::checked_cell::CheckedValueArtifact>,
    owner: Arc<super::admission::RuntimeAdmissionOwner>,
    owner_epoch: u64,
    library: Option<(uuid::Uuid, super::SessionId, PathBuf)>,
    module: SessionModule,
    created: Option<StagedInterfaceFile>,
}

static_assertions::assert_not_impl_any!(StagedCheckedValueInterface: Clone, Copy);

impl StagedCheckedValueInterface {
    pub(super) fn module(&self) -> SessionModule {
        self.module
    }
}

struct StagedInterfaceFile {
    path: PathBuf,
    file: std::fs::File,
    committed: bool,
}

impl Drop for StagedInterfaceFile {
    fn drop(&mut self) {
        if self.committed {
            return;
        }
        // An unrelated replacement must survive cleanup of the original creation.
        if let (Ok(owned), Ok(current)) =
            (self.file.metadata(), std::fs::symlink_metadata(&self.path))
        {
            if owned.dev() == current.dev() && owned.ino() == current.ino() {
                let _ = std::fs::remove_file(&self.path);
            }
        }
    }
}

fn stage_interface_file(
    path: PathBuf,
    bytes: &[u8],
) -> std::io::Result<Option<StagedInterfaceFile>> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
    {
        Ok(file) => {
            let mut creation = StagedInterfaceFile {
                path,
                file,
                committed: false,
            };
            creation.file.write_all(bytes)?;
            Ok(Some(creation))
        }
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            if std::fs::read(&path)?.as_slice() != bytes {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    format!(
                        "original checked interface conflicts with {}",
                        path.display()
                    ),
                ));
            }
            Ok(None)
        }
        Err(error) => Err(error),
    }
}

/// The resident-session substrate: one live [`PreparedEngine`]
/// (`None` until the first turn bootstraps it), the accumulated constructor
/// [`DataConTable`], the [`SessionLib`] persistent declaration environment, the [`BindingTable`] persistent
/// binding store, and the value-binding generation.
///
/// The consumers keep their own higher-level turn orchestration (source
/// wrapping, decl/pure-bind routing, output draining, continuation-id minting)
/// and delegate the machine and persistent-store operations here.
pub struct PersistentSession {
    pub(super) custody_cleanup: Arc<super::resident::CustodyCleanup>,
    pub(super) source_transaction:
        Option<Arc<super::source_admission::RuntimeSourceCompilerTransaction>>,
    admission_owner: Arc<super::admission::RuntimeAdmissionOwner>,
    pub(super) uncertain_source_scopes:
        Arc<parking_lot::Mutex<super::admission::RuntimeUnconfirmedSourceCustody>>,
    /// The resident machine — `None` before the first turn bootstraps it,
    /// `Some` when idle/suspended, and moved out onto the eval thread for a
    /// turn's duration (stowed-XOR-running).
    machine: Option<PreparedEngine>,
    /// Cancellation selected by the current invocation, including bootstrap.
    invocation_cancel: Option<Arc<AtomicBool>>,
    invocation_cpu_budget: Option<Arc<tidepool_codegen::execution_cpu::ExecutionCpuBudget>>,
    /// Names native instance IDs within the exact machine lifetime, including
    /// while the engine is temporarily moved into a machine lease.
    machine_incarnation: Option<tidepool_repr::SessionId>,
    /// The exact bootstrap dependencies sealed by the host's initialization
    /// entry before actor admission. Transfer never imports old heap roots.
    recovery_initialization: Option<RecoveryInitialization>,
    /// Every installation and off-checkout preparation uses this same owner.
    image_registry: Arc<ImageRegistry>,
    /// The constructor metadata unioned across turns (`insert_checked`, monotone:
    /// later turns are a subset), so an ADT value bound earlier renders with real
    /// con names later.
    session_table: DataConTable,
    /// The persistent declaration environment: user `data`/`class`/`f x = …` accumulated as source
    /// across turns, imported by later turns through the gen-versioned module.
    /// `None` for a session with no persistent declaration environment; `Some` for the repl and the
    /// accumulating harness.
    lib: Option<SessionLib>,
    /// The persistent binding store: `name → (SessionVarId, PreparedHandle, Val.G<g>)` for each
    /// materialized bind, seeded into a later fragment's [`ExternalEnv`].
    bindings: BindingTable,
    binding_provenance: HashMap<u64, Arc<super::resident::ProgramProvenance>>,
    /// Immutable scoped semantics, keyed by witnesses from the mutation owners.
    /// Request counters and the ambient injection inventory are refreshed separately.
    compile_views: parking_lot::Mutex<HashMap<ScopeId, Arc<CachedCompileView>>>,
    // Shared invalidation revision for stub inputs and resident hiding.
    // Zero permanently disables cached witnesses after counter exhaustion.
    compiler_input_revision: u64,
    #[cfg(test)]
    compile_view_bytes_hashed: Arc<std::sync::atomic::AtomicUsize>,
    /// Incremental indexes over `bindings`' live set (prepared-import
    /// resolution, retained-import pairs, live module names, root-slot
    /// aliasing refcounts), kept in sync at every bind/evict site below so
    /// no per-turn caller scans the whole live set. See
    /// [`super::binding_table`].
    binding_index: BindingIndex,
    /// Monotonic value-binding generation. Each materialized bind mints a fresh
    /// `Val.G<g>` so its `stableVarId` is collision-free and a rebind shadows
    /// without clobbering the prior root.
    /// Sessions without a library keep a local counter; library-backed sessions
    /// use SessionLib's counter and reservation owner exclusively.
    val_gen: Generation,
    /// The scope forest — one per session, shared by BOTH
    /// stores. The binding store hangs [`BindingTable`] frames off these ids and
    /// the persistent declaration environment keys its per-scope tips off the SAME ids, which is why
    /// neither owns a forest of its own: two forests would be two answers to "is
    /// this scope live", and a scoped decl and a scoped binding would drift.
    /// [`ScopeId::ROOT`] is the flat session every pre-C2 caller lives in.
    scopes: ScopeTree,
    public_visibility_epochs: HashMap<ScopeId, u64>,
    /// How requests interact with the handlers installed for this checkout.
    effect_policy: EffectRunPolicy,
    /// Live-value crossing policy paired with the current effect stack.
    live_payload: LivePayloadPolicy,
    /// JIT nursery size for the resident machine.
    nursery_size: usize,
    /// Value-binding generations minted by [`super::resident::ResidentSession::mount_carrier_in`]
    /// rather than a real bind turn: their `Val.G<g>` source is a hand-written
    /// stub on the session include path, not an extract-compiled `.hi`. A
    /// stub generation must never be named `--inject-val` (no `.hi` exists
    /// for it) — [`Self::live_val_modules`] and [`Self::compile_view_in`]'s
    /// injected set both exclude it, while it stays an ordinary member of
    /// every other live-module computation (unqualified imports, shadowing,
    /// eviction) exactly like a real bind's generation.
    stub_generations: std::collections::BTreeSet<u64>,
    /// Stub generations [`Self::release_binding_roots`] just found fully
    /// unreferenced (no live binding resolves to their `Val.G<g>` module
    /// any more), drained by [`Self::take_retired_stub_sources`]. A caller
    /// with the session root reaps each one's on-disk source
    /// (`super::resident::ResidentSession::reap_evicted_stub_sources_in`) so
    /// a later turn that still names the generation (a declaration module
    /// that imported it before eviction) fails to find the module instead of
    /// silently compiling the stub's own self-referential body — see
    /// `mount_carrier_in`'s doc comment for why that body must never run.
    retired_stub_sources: Vec<Generation>,
}

pub(super) struct WorldDeclarationVisibleBinding {
    pub(super) identity: tidepool_repr::execution_schema::SymbolIdentity,
    pub(super) id: SessionVarId,
    pub(super) defining_scope: u64,
    pub(super) row: Arc<tidepool_toolchain::checked_cell::CheckedValueArtifact>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct CompileViewKey {
    library: uuid::Uuid,
    tip: Generation,
    bindings: BindingScopeWitness,
    compiler_inputs: u64,
    public_epoch: u64,
}

impl CompileViewKey {
    pub(super) fn with_public_epoch(mut self, epoch: u64) -> Self {
        self.public_epoch = epoch;
        self
    }

    pub(super) fn generation(&self) -> Generation {
        self.tip
    }

    pub(super) fn matches_revalidated_bindings<
        E,
        S: std::borrow::Borrow<tidepool_codegen::binding_table::BindingScopeSnapshot>,
    >(
        &self,
        current: &Self,
        issued_scope: &tidepool_codegen::binding_table::BindingScopeSnapshot,
        observe_scope: impl FnOnce() -> Result<S, E>,
    ) -> Result<bool, E> {
        if self.library != current.library
            || self.tip != current.tip
            || self.compiler_inputs != current.compiler_inputs
            || self.public_epoch != current.public_epoch
        {
            return Ok(false);
        }
        self.bindings.matches_revalidated_dependency_snapshot(
            &current.bindings,
            issued_scope,
            observe_scope,
        )
    }
}

impl super::PreparedNotebookGeneration {
    fn prospective_compiler_key(&self) -> Result<CompileViewKey, SessionError> {
        self.compiler_key
            .clone()
            .map(|key| key.with_public_epoch(self.epoch))
            .ok_or(SessionError::WrongPublicManifestTicket)
    }

    fn validate_compiler_world(
        &self,
        completed: &super::CompletedCompilerWorld,
    ) -> Result<(), SessionError> {
        let base = &completed.association.base;
        if !self.owner_stamp.matches(&base.owner)
            || base.epoch != base.owner.epoch()
            || base.scope != self.scope
            || base.key != self.prospective_compiler_key()?
            || base.source.as_ref() != &self.next.references.source
            || !Arc::ptr_eq(
                &completed.custody.original_source,
                completed.custody.target.original_source(),
            )
            || !base
                .original_source
                .matches(&completed.custody.original_source)
            || !base.target.matches(&completed.custody.target)
        {
            return Err(SessionError::WrongPublicManifestTicket);
        }
        Ok(())
    }

    pub fn with_compiler_world(
        self,
        completed: Arc<super::CompletedCompilerWorld>,
    ) -> Result<super::PreparedNotebookGenerationWithWorld, SessionError> {
        self.validate_compiler_world(&completed)?;
        Ok(super::PreparedNotebookGenerationWithWorld {
            prepared: self,
            world: completed,
        })
    }
}

pub(super) struct CachedCompileView {
    key: Option<CompileViewKey>,
    view: SessionCompileView,
    digest: std::sync::OnceLock<[u8; 32]>,
    #[cfg(test)]
    bytes_hashed: Arc<std::sync::atomic::AtomicUsize>,
}

impl CachedCompileView {
    pub(super) fn projection(&self) -> &super::view::CompileViewProjection {
        &self.view.projection
    }

    pub(super) fn matches_key(&self, key: &CompileViewKey) -> bool {
        self.key.as_ref() == Some(key)
    }

    pub(super) fn digest(&self) -> [u8; 32] {
        *self.digest.get_or_init(|| {
            let (digest, bytes_hashed) = self.view.admission_commitment();
            #[cfg(test)]
            self.bytes_hashed.fetch_add(bytes_hashed, Ordering::Relaxed);
            #[cfg(not(test))]
            let _ = bytes_hashed;
            digest
        })
    }
}

struct RecoveryInitialization {
    library: uuid::Uuid,
    manifest_owner: Arc<super::recovery_hydration::OwnedRecoveryManifest>,
    scope: ScopeId,
    owner_epoch: u64,
    machine_incarnation: Option<tidepool_repr::SessionId>,
    sources: Vec<NativeInstanceLease>,
}

/// The committed fact from moving one name into the persistent binding store.
/// Callers use this rather than inferring success from a partly-mutated view.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ValuePlaneCommit {
    pub name: String,
    pub module: SessionModule,
}

/// The committed facts from materializing one complete binding set.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MaterializationSetCommit {
    pub bindings: Vec<ValuePlaneCommit>,
}

/// The committed fact from adding declarations and evicting their same-scope
/// persistent binding names.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DeclarationPlaneCommit {
    pub generation: Generation,
    pub module: SessionModule,
    /// The value/type/class exports GHC reported for the committed source.
    pub items: Vec<super::ExportItem>,
    /// Same-scope materialized values actually evicted by those exports.
    pub evicted_values: Vec<String>,
}

impl Drop for PersistentSession {
    fn drop(&mut self) {
        // Seal the actual issuer before releasing uncertain lexical custody or
        // the native machine. External aliases remain stale after teardown.
        self.admission_owner.seal_session();
        let held = std::mem::take(&mut *self.uncertain_source_scopes.lock());
        drop(held);
    }
}

enum NativeInstallationSource<'a> {
    Unwitnessed,
    Checked(super::turn::CurrentNativeSources<'a>),
}

/// A private World checked under this uninterrupted session borrow. Only
/// the issuing observation may supply private compiler and binding facts.
struct CurrentWorldExecution<'a>(&'a Arc<super::FrozenWorldExecution>);

#[cfg(test)]
thread_local! {
    pub(in crate::session) static VISIBILITY_SNAPSHOTS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

impl PersistentSession {
    /// Own source preparation for callers that hold the session substrate.
    pub fn with_source_compiler_transaction<T>(
        &mut self,
        source: Arc<super::RuntimeOriginalSource>,
        workload: tidepool_toolchain::artifacts::CompileWorkload,
        cancellation: crate::CompilerTransactionCancellation,
        supplemental_hook: Option<super::SourceAdmissionHook>,
        close_sink: impl FnOnce(crate::CompilerTransactionClose),
        action: impl FnOnce(&mut Self, &mut dyn FnMut(crate::CompilerTransactionClose)) -> T,
    ) -> Result<crate::CompilerTransactionSettled<T>, super::SourceAdmissionError> {
        super::source_admission::run_source_compiler_transaction(
            source,
            None,
            workload,
            cancellation,
            supplemental_hook,
            close_sink,
            |context, report| {
                let previous = self.source_transaction.replace(context);
                let result =
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| action(self, report)));
                self.source_transaction = previous;
                match result {
                    Ok(value) => value,
                    Err(panic) => std::panic::resume_unwind(panic),
                }
            },
        )
    }

    /// Build an idle session core. `lib` is the persistent declaration environment (`Some` for the repl
    /// and the accumulating harness; `None` for a session with no persistent declarations). The
    /// machine is not bootstrapped until the first turn.
    pub fn new(lib: Option<SessionLib>, nursery_size: usize) -> Self {
        Self::with_image_registry(lib, nursery_size, Arc::default())
    }

    pub(crate) fn with_image_registry(
        mut lib: Option<SessionLib>,
        nursery_size: usize,
        image_registry: Arc<ImageRegistry>,
    ) -> Self {
        // Recovery retains original type interfaces even when their heap
        // values are lost. Their module identities cannot be issued again.
        if let Some(lib) = &mut lib {
            lib.value_generation = lib
                .value_generation
                .max(lib.log.retained_value_generation_high_water());
        }
        let uncertain_source_scopes = Arc::new(parking_lot::Mutex::new(
            super::admission::RuntimeUnconfirmedSourceCustody::default(),
        ));
        PersistentSession {
            custody_cleanup: Arc::default(),
            source_transaction: None,
            admission_owner: Arc::new(super::admission::RuntimeAdmissionOwner::new(
                &uncertain_source_scopes,
            )),
            uncertain_source_scopes,
            machine: None,
            invocation_cancel: None,
            invocation_cpu_budget: None,
            machine_incarnation: None,
            recovery_initialization: None,
            image_registry,
            session_table: DataConTable::new(),
            lib,
            bindings: BindingTable::new(),
            binding_provenance: HashMap::new(),
            compile_views: parking_lot::Mutex::new(HashMap::new()),
            compiler_input_revision: 1,
            #[cfg(test)]
            compile_view_bytes_hashed: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            binding_index: BindingIndex::new(),
            val_gen: Generation(0),
            scopes: ScopeTree::new(),
            public_visibility_epochs: HashMap::new(),
            effect_policy: EffectRunPolicy::HandleOrSuspend,
            live_payload: LivePayloadPolicy::HASKELL_EFFECT_VALUE,
            nursery_size,
            stub_generations: std::collections::BTreeSet::new(),
            retired_stub_sources: Vec::new(),
        }
    }

    pub(super) fn admission_owner(&self) -> &Arc<super::admission::RuntimeAdmissionOwner> {
        &self.admission_owner
    }

    /// Record that `generation`'s `Val.G<g>` module is a hand-written source
    /// stub (a [`super::resident::HostCarrier`] mount), never an extract
    /// `.hi`. Idempotent.
    pub(super) fn mark_stub_generation(&mut self, generation: Generation) {
        if self.stub_generations.insert(generation.0) {
            self.advance_compiler_input_revision();
        }
    }

    pub(super) fn advance_compiler_input_revision(&mut self) {
        self.compiler_input_revision = if self.compiler_input_revision == 0 {
            0
        } else {
            self.compiler_input_revision.checked_add(1).unwrap_or(0)
        };
    }

    pub(super) fn is_stub_module(&self, module: SessionModule) -> bool {
        self.stub_generations.contains(&module.gen().0)
    }

    /// Drain the stub generations [`Self::release_binding_roots`] has found
    /// fully unreferenced since the last drain. Each one's `.hs` source
    /// should be deleted by a caller holding the session root; the
    /// generation itself has already left [`Self::stub_generations`], so it
    /// no longer appears in [`Self::live_val_modules`] or
    /// [`Self::prepared_retained`] regardless of when (or whether) the file
    /// is actually reaped.
    pub(super) fn take_retired_stub_sources(&mut self) -> Vec<Generation> {
        std::mem::take(&mut self.retired_stub_sources)
    }

    // -- accessors ---------------------------------------------------------

    /// Internal accessor for paths that already established the library.
    /// Fallible admission uses require_lib because heap-only sessions exist.
    pub(super) fn lib(&self) -> &SessionLib {
        #[allow(clippy::expect_used, reason = "decl plane present")]
        self.lib.as_ref().expect("decl plane present")
    }
    pub(super) fn lib_mut(&mut self) -> &mut SessionLib {
        #[allow(clippy::expect_used, reason = "decl plane present")]
        self.lib.as_mut().expect("decl plane present")
    }
    /// Whether this session has a persistent declaration environment.
    pub(super) fn has_lib(&self) -> bool {
        self.lib.is_some()
    }

    pub(super) fn require_lib(&self) -> Result<&SessionLib, SessionError> {
        self.lib
            .as_ref()
            .ok_or(SessionError::MissingDeclarationLibrary)
    }

    pub(super) fn stage_checked_value_interface(
        &self,
        interface: Arc<tidepool_toolchain::checked_cell::CheckedValueArtifact>,
    ) -> Result<StagedCheckedValueInterface, SessionError> {
        let module = interface.owner();
        if module != SessionModule::val(module.gen())
            || !self.binding_index.accepts_value_interface(&interface)
        {
            return Err(SessionError::StaleStagedDeclaration);
        }
        let library = self
            .lib
            .as_ref()
            .map(|lib| (lib.compile_view_identity, lib.id, lib.root.clone()));
        let created = match &library {
            Some((_, _, root)) => stage_interface_file(
                root.join(module.relative_hi_path()),
                interface.bytes_owned(),
            )?,
            None => None,
        };
        Ok(StagedCheckedValueInterface {
            interface,
            owner: self.admission_owner().clone(),
            owner_epoch: self.admission_owner().epoch(),
            library,
            module,
            created,
        })
    }

    /// Recheck an off-checkout stage without publishing it into compiler views.
    pub(super) fn validate_staged_value_interface(
        &self,
        staged: &StagedCheckedValueInterface,
    ) -> Result<(), SessionError> {
        let library = self
            .lib
            .as_ref()
            .map(|lib| (lib.compile_view_identity, lib.id, lib.root.clone()));
        if !Arc::ptr_eq(&staged.owner, self.admission_owner())
            || staged.owner_epoch != self.admission_owner().epoch()
            || staged.library != library
            || staged.module != staged.interface.owner()
            || staged.module != SessionModule::val(staged.module.gen())
            || !self
                .binding_index
                .accepts_value_interface(&staged.interface)
        {
            return Err(SessionError::StaleStagedDeclaration);
        }
        Ok(())
    }

    /// The binding owner validated this token immediately before its native
    /// write under exclusive checkout. Commit has no IO or recoverable failure.
    pub(super) fn commit_staged_value_interface(
        &mut self,
        mut staged: StagedCheckedValueInterface,
    ) {
        self.binding_index.commit_value_interface(staged.interface);
        if let Some(created) = &mut staged.created {
            created.committed = true;
        }
    }

    pub(super) fn retain_checked_value_interface(
        &mut self,
        interface: Arc<tidepool_toolchain::checked_cell::CheckedValueArtifact>,
    ) -> Result<(), SessionError> {
        let module = interface.owner();
        if module != SessionModule::val(module.gen())
            || !self.binding_index.accepts_value_interface(&interface)
        {
            return Err(SessionError::StaleStagedDeclaration);
        }
        // Ordinary completion may settle type evidence before any root is bound.
        // That evidence belongs to its checked snapshot, not the live include tree.
        if !self.binding_index.is_module_live(&module.module_name()) {
            return Ok(());
        }
        let staged = self.stage_checked_value_interface(interface)?;
        self.validate_staged_value_interface(&staged)?;
        self.commit_staged_value_interface(staged);
        Ok(())
    }

    pub(super) fn retained_value_interface(&self, module: SessionModule) -> Option<&Arc<[u8]>> {
        self.binding_index.value_interface(module)
    }

    pub(super) fn retained_checked_value_artifact(
        &self,
        module: SessionModule,
    ) -> Option<&Arc<tidepool_toolchain::checked_cell::CheckedValueArtifact>> {
        self.binding_index.checked_value_artifact(module)
    }

    pub(super) fn mark_legacy_value_interface(&mut self, module: SessionModule) {
        self.binding_index.mark_legacy_interface(module);
    }

    #[cfg(test)]
    pub(super) fn retain_fixture_value_interface(
        &mut self,
        module: SessionModule,
        bytes: Arc<[u8]>,
    ) {
        self.binding_index.retain_fixture_interface(module, bytes);
    }

    /// The persistent binding table (read).
    pub fn bindings(&self) -> &BindingTable {
        &self.bindings
    }
    pub(super) fn acquire_binding_leases(
        &mut self,
        ids: impl IntoIterator<Item = SessionVarId>,
    ) -> std::collections::HashSet<SessionVarId> {
        self.bindings.acquire_leases(ids)
    }

    pub(super) fn release_binding_leases(
        &mut self,
        ids: impl IntoIterator<Item = SessionVarId>,
    ) -> Vec<BindingEntry> {
        self.bindings.release_leases(ids)
    }

    pub(super) fn collect_binding_observations(&mut self) -> Vec<BindingEntry> {
        self.bindings.collect_observations()
    }

    /// One resolution pass over the exact scoped dependency closure. Sorted
    /// IDs preserve the binding owner's choice among same-owner aliases.
    pub(super) fn scoped_prepared_bindings_in(
        &self,
        scope: ScopeId,
    ) -> HashMap<(&SymbolIdentity, SessionModule), &BindingEntry> {
        let mut entries = HashMap::new();
        for id in self
            .bindings
            .scope_reachable_binding_ids(&self.scopes, scope)
        {
            if let Some(entry) = self.bindings.get(id) {
                entries
                    .entry((&entry.value.identity, entry.module))
                    .or_insert(entry);
            }
        }
        entries
    }

    fn resolve_native_binding_custody(
        &self,
        scope: ScopeId,
        requirements: &[tidepool_toolchain::artifact_inventory::NativeBindingRequirement],
    ) -> Result<Vec<SessionVarId>, SessionError> {
        if requirements.is_empty() {
            return Ok(Vec::new());
        }
        let scoped = self.scoped_prepared_bindings_in(scope);
        let mut ids = Vec::with_capacity(requirements.len());
        for requirement in requirements {
            let module = SessionModule::val(Generation(requirement.generation));
            let entry =
                scoped
                    .get(&(&requirement.identity, module))
                    .ok_or(SessionError::InvalidPublicBindingPromotion(
                    tidepool_codegen::binding_table::BindingPromotionError::MissingOrForeignBinding,
                ))?;
            let handle = entry.value.handle;
            if self
                .prepared()
                .and_then(|engine| engine.prepared_handle_of(handle.raw()))
                != Some(handle)
            {
                return Err(SessionError::InvalidPublicBindingPromotion(
                    tidepool_codegen::binding_table::BindingPromotionError::MissingOrForeignBinding,
                ));
            }
            ids.push(entry.id);
        }
        Ok(ids)
    }

    pub(super) fn resolve_native_turn_in(
        &mut self,
        scope: ScopeId,
        code: &super::turn::TurnCode<'_>,
        plan: Arc<super::prepared::NativeInstantiationPlan>,
    ) -> Result<ResolvedNativeTurn, PreparedRuntimeError> {
        if !self.scopes.is_live(scope) || !plan.matches_code(code) {
            return Err(PreparedRuntimeError::SourceScopeAdmission);
        }
        let certification = code
            .certification()
            .ok_or_else(|| PreparedRuntimeError::certified_target_owners())?;
        let current = certification
            .current_native_sources(code.prepared())
            .map_err(|error| PreparedRuntimeError::NativeSourceEvidence(Box::new(error)))?
            .ok_or_else(|| PreparedRuntimeError::certified_target_owners())?;
        let sources = super::prepared::NativeInstallationSources::current(&plan, &current)?;
        let selection = self
            .bindings
            .native_domain_selection_in(&self.scopes, scope)
            .map_err(|_| PreparedRuntimeError::SourceScopeAdmission)?;
        let snapshot = self
            .bindings
            .scope_snapshot(&self.scopes, scope)
            .map_err(|_| PreparedRuntimeError::SourceScopeAdmission)?;
        let super::turn::TurnPurpose::Execution { execution, prefix } = certification.purpose()
        else {
            return Err(PreparedRuntimeError::certified_target_owners());
        };
        let inputs = prefix
            .scoped_inputs_for(self, execution)
            .map_err(|error| PreparedRuntimeError::CheckedInputs(Box::new(error)))?;
        let instantiation = self.instantiate_native_plan_in(
            scope,
            &plan,
            Some((execution.item(), prefix.admission().digest())),
            selection,
            |requirement| {
                inputs.resolve_native_requirement(prefix, execution, plan.linked(), requirement)
            },
        )?;
        Ok(ResolvedNativeTurn {
            instantiation,
            sources,
            inputs: ResolvedNativeInputs::Scoped {
                inputs,
                item: execution.item().clone(),
                admission_digest: prefix.admission().digest(),
            },
            snapshot,
        })
    }

    pub(super) fn instantiate_native_plan_in(
        &mut self,
        scope: ScopeId,
        plan: &Arc<super::prepared::NativeInstantiationPlan>,
        expected_execution: Option<(
            &tidepool_toolchain::checked_cell::ExactCheckedItem,
            [u8; 32],
        )>,
        selection: tidepool_codegen::prepared_program::NativeDomainSelection,
        retained: impl FnMut(
            &Arc<super::prepared::RetainedNativeRequirement>,
        )
            -> Result<super::admission::AuthorizedRetainedValue, PreparedRuntimeError>,
    ) -> Result<super::prepared::NativeInstantiation, PreparedRuntimeError> {
        let Self {
            bindings,
            scopes,
            machine,
            ..
        } = self;
        Self::settle_native_domain_retirements(bindings, machine.as_mut());
        plan.instantiate(
            expected_execution,
            selection,
            |request, selected| {
                let permit = bindings
                    .native_slot_permit_in(scopes, scope, request)
                    .map_err(|_| PreparedRuntimeError::SourceScopeAdmission)?;
                let witness = match machine.as_mut() {
                    Some(engine) => engine.lookup_world_native_slot(&permit, selected)?,
                    None if selected.is_none() => None,
                    None => return Err(PreparedRuntimeError::SourceScopeAdmission),
                };
                Ok((permit, witness))
            },
            retained,
        )
    }

    fn settle_native_domain_retirements(
        bindings: &mut BindingTable,
        machine: Option<&mut PreparedEngine>,
    ) {
        let retired = bindings.take_native_domain_retirements();
        if let Some(engine) = machine {
            engine.retire_world_native_domains(retired);
        }
    }

    pub(super) fn install_native_turn_in(
        &mut self,
        scope: ScopeId,
        metadata: &DataConTable,
        resolved: ResolvedNativeTurn,
    ) -> Result<InstalledCertifiedTurn, PreparedRuntimeError> {
        self.admit_source_work_in(scope)
            .map_err(PreparedRuntimeError::SourceAdmission)?;
        if !self.scopes.is_live(scope)
            || self
                .bindings
                .scope_snapshot(&self.scopes, scope)
                .map_err(|_| PreparedRuntimeError::SourceScopeAdmission)?
                != resolved.snapshot
        {
            return Err(PreparedRuntimeError::SourceScopeAdmission);
        }
        if let ResolvedNativeInputs::Scoped {
            inputs,
            item,
            admission_digest,
        } = &resolved.inputs
        {
            inputs
                .validate_native_values(
                    self,
                    item,
                    *admission_digest,
                    resolved.instantiation.plan().linked(),
                    resolved.instantiation.retained_values(),
                )
                .map_err(|error| PreparedRuntimeError::CheckedInputs(Box::new(error)))?;
        }
        let historical = resolved
            .instantiation
            .historical_source_admission(&resolved.sources)?;
        if !historical.is_empty() {
            self.source_transaction
                .as_ref()
                .ok_or(super::SourceAdmissionError::MissingTransaction)?
                .admit_native_sources(&historical)
                .map_err(PreparedRuntimeError::SourceAdmission)?;
        }
        let plan = resolved.instantiation.plan();
        let admitted_metadata = self.stage_install_metadata(
            Some(metadata),
            plan.target_constructors(),
            plan.dependency_constructors(),
        )?;
        let mut bootstrap = if self.machine.is_none() {
            Some(PreparedEngine::empty_certified(
                self.nursery_size,
                self.certified_image_registry(),
            )?)
        } else {
            None
        };
        let engine = bootstrap
            .as_mut()
            .or(self.machine.as_mut())
            .expect("native machine exists or was constructed");
        engine.set_invocation_cancel(self.invocation_cancel.clone());
        engine.set_invocation_cpu_budget(self.invocation_cpu_budget.clone());
        let staged = engine.install_native_turn(
            &resolved.instantiation,
            &resolved.sources,
            &self.bindings,
            &self.scopes,
            scope,
        )?;
        self.finish_certified_turn_in(
            scope,
            bootstrap,
            staged,
            admitted_metadata,
            resolved.snapshot,
        )
    }

    pub(crate) fn install_runtime_target_in(
        &mut self,
        scope: ScopeId,
        targets: &crate::RuntimePreparedTargets,
        name: &str,
    ) -> Result<InstalledCertifiedTurn, PreparedRuntimeError> {
        let source = self
            .source_transaction
            .as_ref()
            .ok_or(super::SourceAdmissionError::MissingTransaction)?;
        let target = (scope != ScopeId::ROOT)
            .then(|| self.source_lease_in(scope))
            .transpose()?;
        source.admit_original(&targets.source, target)?;
        let compiled = super::turn::CompiledTurn::from_runtime_target(targets, name)
            .map_err(|error| PreparedRuntimeError::NativeSourceEvidence(Box::new(error)))?;
        let plan = super::prepared::ClosedInstantiationPlan::prepare_for_engine(
            &compiled,
            &self.certified_image_registry(),
            self.prepared(),
        )?;
        let origin = super::resident::CapturedSourceOrigin::from_runtime_targets(targets);
        self.install_closed_turn_in(scope, compiled.table(), &plan, &origin)
    }

    pub(super) fn resolve_closed_turn_in(
        &mut self,
        scope: ScopeId,
        plan: &super::prepared::ClosedInstantiationPlan,
        origin: &super::resident::CapturedSourceOrigin,
    ) -> Result<ResolvedNativeTurn, PreparedRuntimeError> {
        if !self.scopes.is_live(scope) {
            return Err(PreparedRuntimeError::SourceScopeAdmission);
        }
        let transaction = self
            .source_transaction
            .as_ref()
            .ok_or(super::SourceAdmissionError::MissingTransaction)?;
        let target = (scope != ScopeId::ROOT)
            .then(|| self.source_lease_in(scope))
            .transpose()?;
        origin.admit_install(transaction, target)?;
        let selection = self
            .bindings
            .native_domain_selection_in(&self.scopes, scope)
            .map_err(|_| PreparedRuntimeError::SourceScopeAdmission)?;
        let snapshot = self
            .bindings
            .scope_snapshot(&self.scopes, scope)
            .map_err(|_| PreparedRuntimeError::SourceScopeAdmission)?;
        let instantiation =
            self.instantiate_native_plan_in(scope, plan.native(), None, selection, |_| {
                Err(PreparedRuntimeError::certified_target_owners())
            })?;
        Ok(ResolvedNativeTurn {
            instantiation,
            sources: super::prepared::NativeInstallationSources::closed(plan, origin),
            inputs: ResolvedNativeInputs::Closed,
            snapshot,
        })
    }

    pub(super) fn install_closed_turn_in(
        &mut self,
        scope: ScopeId,
        metadata: &DataConTable,
        plan: &super::prepared::ClosedInstantiationPlan,
        origin: &super::resident::CapturedSourceOrigin,
    ) -> Result<InstalledCertifiedTurn, PreparedRuntimeError> {
        let resolved = self.resolve_closed_turn_in(scope, plan, origin)?;
        self.install_native_turn_in(scope, metadata, resolved)
    }

    fn finish_certified_turn_in(
        &mut self,
        scope: ScopeId,
        mut bootstrap: Option<PreparedEngine>,
        staged: super::prepared::CertifiedTurnInstall,
        admitted_metadata: DataConTable,
        snapshot: tidepool_codegen::binding_table::BindingScopeSnapshot,
    ) -> Result<InstalledCertifiedTurn, PreparedRuntimeError> {
        let engine = bootstrap
            .as_mut()
            .or(self.machine.as_mut())
            .expect("staged machine remains installed");
        let native_sources = staged.native_sources().clone();
        let (target, keys) =
            engine.commit_certified_turn(&mut self.bindings, &self.scopes, scope, staged)?;
        let binding_snapshot = Arc::new(keys.scope_snapshot_after_registration(scope, snapshot));
        self.session_table = admitted_metadata;
        if let Some(engine) = bootstrap {
            self.machine = Some(engine);
            self.ensure_machine_incarnation();
        }
        if !keys.is_empty() {
            self.advance_public_visibility(scope);
        }
        Ok(InstalledCertifiedTurn {
            program: target,
            registration: NativeTurnRegistration {
                sources: keys,
                world: None,
            },
            native_sources,
            binding_snapshot,
        })
    }

    /// Only native source registration or its exact reversal ran during this
    /// checkout. Preserve every source and issuer observation. Exhausted
    /// witnesses disable reuse without making a committed edit fallible.
    fn update_native_world(
        &mut self,
        current: &Arc<super::inspection::InspectionWorldAssociation>,
        snapshot: Arc<tidepool_codegen::binding_table::BindingScopeSnapshot>,
    ) -> Option<Arc<super::inspection::InspectionWorldAssociation>> {
        let scope = current.base.scope;
        let key = self.compile_view_key_in(scope);
        let world = &mut self
            .lib_mut()
            .tips
            .get_mut(&scope)
            .expect("native registration preserves its admitted scope")
            .inspection_world;
        let Some(key) = key else {
            world.evict();
            return None;
        };
        let updated = Arc::new(super::inspection::InspectionWorldAssociation {
            base: super::inspection::InspectionWorldBase {
                key,
                binding_snapshot: snapshot,
                ..current.base.clone()
            },
            world: current.world.clone(),
        });
        world.install(updated.clone());
        Some(updated)
    }

    /// Reverse only the exact install delta. A replaced or independently
    /// mutated scope still gets its native cleanup but cannot be re-certified.
    pub(super) fn retire_failed_turn_source_instances(
        &mut self,
        scope: ScopeId,
        registration: &NativeTurnRegistration,
    ) -> bool {
        let restore = registration.world.as_ref().and_then(|pin| {
            let (anchor, installed_key, before) = match pin {
                NativeWorldRollback::Checked { installed, before } => {
                    (installed, &installed.base.key, before)
                }
                NativeWorldRollback::PrivateHost {
                    original,
                    installed_key,
                } => (original, installed_key, &original.base.binding_snapshot),
            };
            let base = &anchor.base;
            let current = self
                .lib
                .as_ref()?
                .tips
                .get(&scope)?
                .inspection_world
                .live()?;
            (scope == base.scope
                && Arc::ptr_eq(current, anchor)
                && Arc::ptr_eq(&base.owner, self.admission_owner())
                && base.epoch == self.admission_owner().epoch()
                && self
                    .source_lease_in(scope)
                    .is_ok_and(|lease| base.target.matches(&lease))
                && self.compile_view_key_in(scope).as_ref() == Some(installed_key))
            .then_some((anchor, before))
        });
        let Some(released) = self
            .bindings
            .rollback_source_admission(scope, &registration.sources)
        else {
            return false;
        };
        self.release_source_instance_roots(released);
        if !registration.is_empty() {
            self.advance_public_visibility(scope);
        }
        if let Some((anchor, before)) = restore {
            self.update_native_world(anchor, before.clone());
        }
        true
    }

    pub(super) fn release_binding_roots(&mut self, entries: Vec<BindingEntry>) -> usize {
        let mut released = 0usize;
        for entry in entries {
            self.binding_provenance.remove(&entry.id.raw());
            let module = entry.module;
            // `on_evict` is the single point of truth for whether any OTHER
            // live entry still shares this handle (an alias published by
            // `bind_alias_in`, or a same-batch sibling evicted alongside
            // this entry) -- replacing the old whole-table scan. It must run
            // exactly once per entry that leaves `live`, which this is.
            let safe_to_release = self.binding_index.on_evict(&entry);
            // This is THE single point where any binding -- from ANY
            // eviction path (a request-carrier retire, a scope close, a
            // declaration replacing same-scope names, an expired
            // observation) -- leaves `live`. A stub generation whose module
            // no longer resolves from any live entry is retired here,
            // synchronously with the bookkeeping: it stops being excluded
            // from `--inject-val`-style exclusion via `stub_generations` at
            // the exact moment it stops being reachable, matching a real
            // binding's eviction instead of lingering as a phantom stub.
            if self.is_stub_module(module)
                && !self.binding_index.is_module_live(&module.module_name())
            {
                self.stub_generations.remove(&module.gen().0);
                self.advance_compiler_input_revision();
                self.retired_stub_sources.push(module.gen());
            }
            if !safe_to_release {
                continue;
            }
            // A prepared binding's root IS its adopted handle: releasing
            // the handle deregisters the root.
            if let (BoundValue { handle, .. }, Some(engine)) = (&entry.value, self.machine.as_mut())
            {
                if engine.release(*handle) {
                    released += 1;
                }
            }
        }
        released
    }

    fn release_source_instance_roots(&mut self, leases: Vec<NativeInstanceLease>) -> usize {
        let mut released = 0;
        for lease in leases {
            if self
                .machine
                .as_mut()
                .is_some_and(|engine| engine.release(lease.handle()))
            {
                released += 1;
            } else {
                panic!("retired source instance has no registered machine root");
            }
        }
        released
    }

    /// Drop one newly published value when no compiled turn can yet have
    /// captured it. This is deliberately narrower than name retraction:
    /// callers must supply the exact id, so an older captured generation is
    /// never disturbed.
    pub fn discard_unleased_binding(&mut self, id: SessionVarId) -> bool {
        let Some(entry) = self.bindings.remove_live(id) else {
            return false;
        };
        self.release_binding_roots(vec![entry]);
        true
    }

    /// Retire one owner while preserving it until any existing dependency
    /// lease settles. This is the request-carrier lifecycle primitive.
    pub fn retire_binding_owner(&mut self, id: SessionVarId) {
        if let Some(entry) = self.bindings.retire_owner(id) {
            self.release_binding_roots(vec![entry]);
        }
    }
    pub(super) fn retire_binding_owner_with_scope_snapshot(
        &mut self,
        scope: ScopeId,
        id: SessionVarId,
    ) -> Result<Arc<tidepool_codegen::binding_table::BindingScopeSnapshot>, SessionError> {
        let next_epoch = self.prepare_public_visibility_advance(scope)?;
        let (retired, snapshot) = self
            .bindings
            .retire_owner_with_scope_snapshot(&self.scopes, scope, id)
            .map_err(SessionError::InvalidPublicBindingPromotion)?;
        if let Some(entry) = retired {
            self.release_binding_roots(vec![entry]);
        }
        self.commit_public_visibility_advance(scope, next_epoch);
        Ok(snapshot)
    }

    /// The accumulated constructor table.
    pub fn session_table(&self) -> &DataConTable {
        &self.session_table
    }
    /// The current value-binding generation.
    pub fn val_gen(&self) -> Generation {
        self.lib
            .as_ref()
            .map_or(self.val_gen, |lib| lib.value_generation)
    }
    /// Advance the value-module generation high-water mark.
    pub fn set_val_gen(&mut self, g: Generation) {
        // MONOTONIC MAX, not assignment: with any-order resume, two in-flight
        // bind turns can materialize out of mint order —
        // gen 7 completing before gen 6. A plain assignment would REWIND the
        // counter on the late gen-6 materialization, and the next mint would
        // re-issue 7, colliding with the live Val.G7. Generations are only
        // ever bumped, never reused (`Generation::next`'s contract) — this
        // preserves it when inherited or already-issued identities settle.
        let consumed = match &mut self.lib {
            Some(lib) => &mut lib.value_generation,
            None => &mut self.val_gen,
        };
        if g > *consumed {
            *consumed = g;
        }
    }

    pub(super) fn reserve_value_generations(
        &mut self,
        count: u64,
    ) -> Result<(Generation, Generation), SessionError> {
        match &mut self.lib {
            Some(lib) => lib.reserve_value_generations(count),
            None => {
                let first = super::generation_lease::requested_end(self.val_gen, 1)?;
                let end = super::generation_lease::requested_end(self.val_gen, count)?;
                super::generation_lease::requested_end(end, 1)?;
                self.val_gen = end;
                Ok((first, end))
            }
        }
    }
    pub fn effect_policy(&self) -> EffectRunPolicy {
        self.effect_policy
    }

    #[must_use]
    pub fn live_payload_policy(&self) -> LivePayloadPolicy {
        self.live_payload
    }

    /// Select request routing and live-value crossing for the next checkout.
    pub fn set_effect_execution(
        &mut self,
        effect_policy: EffectRunPolicy,
        live_payload: LivePayloadPolicy,
    ) {
        self.effect_policy = effect_policy;
        self.live_payload = live_payload;
    }
    /// Whether the first prepared program has installed the session machine.
    pub fn is_bootstrapped(&self) -> bool {
        self.machine.is_some()
    }

    /// Native group matching requires the same physical compiled images.
    pub(crate) fn certified_image_registry(&self) -> Arc<ImageRegistry> {
        Arc::clone(&self.image_registry)
    }

    pub(crate) fn replace_invocation_cancel(
        &mut self,
        cancel: Option<Arc<AtomicBool>>,
    ) -> Option<Arc<AtomicBool>> {
        if let Some(engine) = self.machine.as_mut() {
            engine.set_invocation_cancel(cancel.clone());
        }
        std::mem::replace(&mut self.invocation_cancel, cancel)
    }

    pub(crate) fn replace_invocation_cpu_budget(
        &mut self,
        budget: Option<Arc<tidepool_codegen::execution_cpu::ExecutionCpuBudget>>,
    ) -> Option<Arc<tidepool_codegen::execution_cpu::ExecutionCpuBudget>> {
        if let Some(engine) = self.machine.as_mut() {
            engine.set_invocation_cpu_budget(budget.clone());
        }
        std::mem::replace(&mut self.invocation_cpu_budget, budget)
    }

    pub(super) fn mount_cancelled(&mut self, realm: RealmId) -> bool {
        self.invocation_cancel
            .as_ref()
            .is_some_and(|cancel| cancel.load(Ordering::Acquire))
            || self
                .machine
                .as_mut()
                .is_some_and(|engine| engine.cancel_handle(realm).is_cancelled())
    }

    /// The prepared engine, once the first prepared turn has installed it.
    pub(crate) fn prepared(&self) -> Option<&PreparedEngine> {
        self.machine.as_ref()
    }

    /// The prepared engine, once the first prepared turn has installed it.
    pub fn prepared_mut(&mut self) -> Option<&mut PreparedEngine> {
        self.machine.as_mut()
    }

    /// The prepared engine, or a typed refusal before the machine is installed.
    pub fn require_prepared(&mut self) -> Result<&mut PreparedEngine, PreparedRuntimeError> {
        self.prepared_mut()
            .ok_or(PreparedRuntimeError::MachineNotInstalled)
    }

    /// The continuation ids parked on this session's machine: the ground
    /// truth a hole is reconciled against after a
    /// failed resume. Empty before the machine exists.
    #[must_use]
    pub fn parked_ids(&self) -> Vec<ContinuationId> {
        self.machine
            .as_ref()
            .map(PreparedEngine::parked_ids)
            .unwrap_or_default()
    }

    /// Whether the resident machine can safely accept another entry.
    ///
    /// `None` means this session has not bootstrapped a machine yet. Once a
    /// machine exists, language failures and cancellation leave it
    /// [`MachineDisposition::Reusable`], while failures that make heap or code
    /// integrity uncertain monotonically make it
    /// [`MachineDisposition::Unavailable`]. Source recovery is a separate
    /// declaration-environment report and never changes this decision.
    #[must_use]
    pub fn machine_disposition(&self) -> Option<MachineDisposition> {
        self.machine.as_ref().map(PreparedEngine::disposition)
    }

    /// Cancellation handle for this capacity-one registry resource scope.
    pub fn cancel_handle(&mut self) -> Option<CancelHandle> {
        self.machine
            .as_mut()
            .map(|engine| engine.cancel_handle(RealmId::ROOT))
    }

    /// The runtime resource scope owning the frame parked under `id`,
    /// `None` before the machine exists or if `id` names no live frame.
    #[must_use]
    pub fn parked_realm(&self, id: ContinuationId) -> Option<RealmId> {
        self.machine.as_ref()?.parked_realm(id)
    }

    /// Close a runtime resource scope on the resident machine:
    /// `(frames, handles_released)`. `(0, 0)` when the
    /// machine is not yet booted or the resource scope owns nothing (idempotent).
    pub fn close_realm(&mut self, realm: RealmId) -> (usize, usize) {
        self.machine
            .as_mut()
            .map_or((0, 0), |engine| engine.close_realm(realm))
    }

    /// Prepared-machine residency counters; `None` before bootstrap.
    #[must_use]
    pub fn residency(&self) -> Option<ResidencyCounts> {
        self.machine.as_ref().map(PreparedEngine::residency)
    }

    /// Lifetime `(functions, code_bytes)` of Cranelift work this session's
    /// installs caused; `None` before the prepared machine is installed.
    #[must_use]
    pub fn codegen_totals(&self) -> Option<(u64, u64)> {
        self.machine.as_ref().map(PreparedEngine::codegen_totals)
    }

    /// Prepared old-space bytes as of the last successful between-turn
    /// collection; `None` before the machine has
    /// bootstrapped.
    #[must_use]
    pub fn old_bytes(&self) -> Option<usize> {
        self.machine.as_ref().map(PreparedEngine::old_bytes)
    }

    /// Current old-space allocation; `None` before bootstrap.
    #[must_use]
    pub fn current_old_bytes(&self) -> Option<usize> {
        self.machine.as_ref().map(PreparedEngine::current_old_bytes)
    }

    /// Read-only heap/GC snapshot; `None` before bootstrap.
    #[must_use]
    pub fn heap_stats(&self) -> Option<tidepool_codegen::machine::HeapStats> {
        self.machine.as_ref().map(PreparedEngine::heap_stats)
    }

    // -- table accumulation ------------------------------------------------

    /// Seed representation metadata for a session without a code installation.
    /// Native installation admits its own validated metadata transactionally.
    pub fn seed_session_table(&mut self, table: DataConTable) {
        self.session_table = table;
    }

    /// Union `table`'s constructors into the accumulated session table
    /// A conflicting constructor identity or shape rejects the entire batch;
    /// accepted prefixes never leak from a failed metadata admission.
    ///
    /// A turn's table is normally a SUBSET of what earlier turns already
    /// accumulated, so entries already present with identical metadata are
    /// filtered out before touching the table at all — no clone, no index
    /// work, no sort for the steady-state no-new-constructors turn. What
    /// remains is batched through [`DataConTable::extend_checked`], which
    /// sorts each affected `by_type_name` bucket once instead of once per
    /// insert.
    pub fn merge_table(&mut self, table: &DataConTable) -> Result<(), String> {
        let turn_cons = table.iter().count();
        let incoming: Vec<DataCon> = table
            .iter()
            .filter(|&dc| self.session_table.get(dc.id) != Some(dc))
            .cloned()
            .collect();
        if incoming.is_empty() {
            return Ok(());
        }
        log::debug!(
            target: "tidepool::session",
            "merge_table turn_cons={turn_cons} skipped={} applied={} session_cons_before={}",
            turn_cons - incoming.len(),
            incoming.len(),
            self.session_table.len(),
        );
        self.merge_constructor_batch(incoming)
    }

    fn merge_constructor_batch(
        &mut self,
        incoming: impl IntoIterator<Item = DataCon>,
    ) -> Result<(), String> {
        let mut candidate = self.session_table.clone();
        candidate
            .extend_checked(incoming)
            .map_err(|e| format!("session DataConTable collision: {e}"))?;
        self.session_table = candidate;
        Ok(())
    }

    // -- machine lifecycle -------------------------------------------------
    //
    // The complete PreparedEngine moves under the stowed-XOR-running
    // discipline. Binding metadata carries identities and stays auto-Send;
    // only the machine resolves them under exclusive invocation ownership.
    // MachineLease restores the engine after a turn on another thread.

    /// Install a prepared turn's program. Every declared global resolves
    /// to a live binding by its recorded import identity.
    /// Compiler consumers supply their original table for validation before
    /// supplementation; metadata-free low-level programs project declarations.
    pub fn install_prepared(
        &mut self,
        prepared: PreparedProgram,
        metadata: Option<&DataConTable>,
    ) -> Result<tidepool_codegen::prepared_program::ProgramId, PreparedRuntimeError> {
        self.install_prepared_with_sources(prepared, metadata)
            .map(|(program, _)| program)
    }

    pub(crate) fn install_prepared_with_sources(
        &mut self,
        prepared: PreparedProgram,
        metadata: Option<&DataConTable>,
    ) -> Result<(ProgramId, NativeSourceCustody), PreparedRuntimeError> {
        self.admit_source_work_in(ScopeId::ROOT)?;

        let admitted_metadata = self.stage_install_metadata(
            metadata,
            prepared.constructors().iter(),
            std::iter::empty(),
        )?;
        let program = match self.machine.as_mut() {
            None => {
                let (mut engine, program) = PreparedEngine::bootstrap_shared(
                    prepared,
                    self.nursery_size,
                    Some(self.certified_image_registry()),
                )?;
                engine.set_invocation_cancel(self.invocation_cancel.clone());
                engine.set_invocation_cpu_budget(self.invocation_cpu_budget.clone());
                self.machine = Some(engine);
                self.ensure_machine_incarnation();
                program
            }
            Some(engine) => {
                engine.install(prepared, &self.bindings, &self.binding_index, &|entry| {
                    self.binding_provenance
                        .get(&entry.id.raw())
                        .map(|owner| owner.source_custody())
                })?
            }
        };
        self.session_table = admitted_metadata;
        let sources = self
            .machine
            .as_ref()
            .expect("successful install owns its engine")
            .installed_program_sources(program)
            .clone();
        Ok((program, sources))
    }

    /// Import native roots and admit their constructor declarations to the host
    /// decoder together. A heap constructor can travel without its defining image.
    pub(super) fn import_prepared_parcel(
        &mut self,
        parcel: Parcel,
        owner: RealmId,
    ) -> Result<ValueHandle, PreparedRuntimeError> {
        let admitted_metadata = self.stage_install_metadata(
            None,
            parcel.constructors().iter().map(|row| &row.declaration),
            parcel
                .images()
                .iter()
                .flat_map(|entry| entry.image.constructor_declarations()),
        )?;
        let imported = self.require_prepared()?.import_parcel(parcel, owner)?;
        self.session_table = admitted_metadata;
        Ok(imported)
    }

    fn stage_install_metadata<'a>(
        &self,
        metadata: Option<&DataConTable>,
        target: impl Iterator<Item = &'a tidepool_repr::execution_schema::ConstructorDecl> + Clone,
        dependencies: impl Iterator<Item = &'a tidepool_repr::execution_schema::ConstructorDecl>,
    ) -> Result<DataConTable, PreparedRuntimeError> {
        if let Some(metadata) = metadata {
            for declaration in target.clone() {
                metadata.validate_constructors(std::slice::from_ref(declaration))?;
            }
        }
        Ok(self
            .session_table
            .stage_constructor_admission(metadata, target.chain(dependencies))?)
    }

    pub(crate) fn ensure_machine_incarnation(&mut self) {
        self.machine_incarnation
            .get_or_insert_with(super::registry::fresh_session_id);
    }

    /// The live prepared bindings a later turn compiles against: each one's
    /// import identity and the generation it was bound at, declared to the
    /// extractor as retained generations so the projection links against the
    /// binding instead of recompiling a body it does not have.
    #[must_use]
    pub fn prepared_retained(&self) -> Vec<(SymbolIdentity, u64)> {
        self.binding_index.prepared_retained()
    }

    /// Move the resident machine out onto a [`MachineLease`] (to run a turn on
    /// a fresh big-stack eval thread — the machine is `Send`, the rest of the
    /// session is not). The lease mutably borrows this session for its whole
    /// lifetime and restores the SAME machine into it on `Drop` — there is no
    /// way to reach the emptied-slot state through a public method, and no way
    /// to hand the lease's machine to a different session's restore (the lease
    /// borrows the session it took from and nothing else). Panics if the
    /// machine is not bootstrapped or is already leased.
    pub fn lease_machine(&mut self) -> MachineLease<'_> {
        #[allow(
            clippy::expect_used,
            reason = "machine present (idle or suspended) before a turn"
        )]
        let machine = self
            .machine
            .take()
            .expect("machine present (idle or suspended) before a turn");
        MachineLease {
            session: self,
            machine: Some(machine),
        }
    }

    // There is deliberately no `drop_machine`: tearing a session down means
    // dropping the whole `PersistentSession` (which frees the heap through the
    // machine's own `Drop`). A method that emptied the machine slot in place
    // would invalidate every retained binding handle while leaving its lexical
    // metadata live. Session teardown settles both owners together.

    // -- persistent binding bookkeeping ----------------------------------

    /// Record a materialized value binding in the persistent binding store.
    pub fn bind(&mut self, entry: BindingEntry) -> Result<(), SessionError> {
        self.bind_in(ScopeId::ROOT, entry)
    }

    /// Module names of every live value binding — injected (`--inject-val`) AND
    /// so already-compiled fragments / closure captures keep resolving. Includes
    /// shadowed older gens.
    pub fn live_val_modules(&self) -> Vec<String> {
        if self.stub_generations.is_empty() {
            return self.binding_index.live_modules();
        }
        let stub_names: std::collections::BTreeSet<String> = self
            .stub_generations
            .iter()
            .map(|gen| SessionModule::val(Generation(*gen)).module_name())
            .collect();
        self.binding_index
            .live_modules()
            .into_iter()
            .filter(|module| !stub_names.contains(module))
            .collect()
    }

    /// The CURRENT (newest) `Val.G<g>` module per still-live name — what a turn
    /// IMPORTS unqualified (excludes shadowed older gens, which would make a
    /// rebound name an ambiguous occurrence).
    pub fn current_val_modules(&self) -> Vec<String> {
        let mut v: Vec<String> = self
            .bindings
            .iter_current()
            .map(|(_, entry)| entry.module.module_name())
            .collect();
        v.sort();
        v.dedup();
        v
    }

    #[must_use]
    pub fn next_lib_module(&self) -> Option<SessionModule> {
        self.lib.as_ref().and_then(|lib| lib.next_module().ok())
    }

    /// Snapshot the exact source-side environment visible from `scope` so a
    /// caller can release its machine borrow before invoking GHC. Returns
    /// `None` for a dead scope, a session without a declaration/include
    /// persistent binding store, or an exhausted value namespace.
    pub fn compile_view_in(&self, scope: ScopeId) -> Option<SessionCompileView> {
        tidepool_toolchain::timing::record_host_work(
            tidepool_toolchain::timing::HostWorkCounter::CompileViewCapture,
            1,
        );
        let cached = self.scoped_compile_view_in(scope)?;
        cached.digest();
        let injected_values = self
            .bindings
            .live_modules()
            .inspect(|_| {
                tidepool_toolchain::timing::record_host_work(
                    tidepool_toolchain::timing::HostWorkCounter::InjectedValueVisit,
                    1,
                );
            })
            .filter(|module| !self.is_stub_module(*module))
            .collect();
        Some(
            cached
                .view
                .with_request_inventory(injected_values, self.val_gen().next()),
        )
    }

    pub(super) fn compile_view_digest_in(&self, scope: ScopeId) -> Option<[u8; 32]> {
        self.scoped_compile_view_in(scope).map(|view| view.digest())
    }

    pub(super) fn capture_inspection_scope_in(
        &self,
        scope: ScopeId,
        source_revision: &[u8],
        selected_imports: &super::SourceImports,
        inputs: &super::RuntimeCompileInputs,
        actor: Option<&super::InspectionActorObservation>,
        label: super::NameScope,
    ) -> Result<super::inspection::InspectionScopeSnapshot, SessionError> {
        if !self.scopes.is_live(scope) {
            return Err(SessionError::DeadScope(scope));
        }
        let base = self
            .scoped_compile_view_in(scope)
            .ok_or(SessionError::MissingDeclarationLibrary)?;
        let generation = base
            .key
            .as_ref()
            .ok_or(SessionError::StaleStagedDeclaration)?
            .generation()
            .0;
        Ok(super::inspection::InspectionScopeSnapshot {
            base,
            generation,
            runtime_scope: scope,
            source_revision: Arc::from(source_revision),
            selected_imports: selected_imports.clone(),
            inputs: inputs.clone(),
            actor: actor.cloned(),
            scope: label,
        })
    }

    pub(super) fn capture_inspection_world_in(
        &self,
        scope: ScopeId,
        source: &super::GenerationArtifactReference,
        original_source: &Arc<super::RuntimeOriginalSource>,
        residency: super::ResidentSessionResidency,
        hidden: impl Fn(tidepool_repr::SessionVarId) -> bool,
    ) -> Result<super::inspection::AdmittedInspectionWorld, SessionError> {
        residency.validate_for(self)?;
        use super::inspection::{AdmittedInspectionWorld, InspectionWorldInputs};
        let key = self
            .compile_view_key_in(scope)
            .ok_or(SessionError::StaleStagedDeclaration)?;
        if let Some(association) = self
            .lib()
            .tips
            .get(&scope)
            .and_then(|state| state.inspection_world.live())
            .filter(|association| {
                self.inspection_world_base_is_current(&association.base, source, original_source)
            })
        {
            tidepool_toolchain::timing::record_host_work(
                tidepool_toolchain::timing::HostWorkCounter::WorldBorrowHit,
                1,
            );
            return Ok(AdmittedInspectionWorld {
                base: association.base.clone(),
                custody: association.base.acquire_custody(residency)?,
                inputs: InspectionWorldInputs::Published {
                    world: association.world.clone(),
                    primary: self.lib().current_exact_context_in(scope),
                },
                observation: None,
            });
        }
        self.capture_compiler_world_with_context(
            scope,
            source,
            original_source,
            residency,
            hidden,
            key,
            self.lib().current_exact_context_in(scope),
        )
    }

    /// Capture actual bindings and lexical selections against an owner-selected
    /// primary context. Prospective publication must never borrow the old World.
    pub(super) fn capture_compiler_world_with_context(
        &self,
        scope: ScopeId,
        source: &super::GenerationArtifactReference,
        original_source: &Arc<super::RuntimeOriginalSource>,
        residency: super::ResidentSessionResidency,
        hidden: impl Fn(tidepool_repr::SessionVarId) -> bool,
        key: CompileViewKey,
        primary: Option<Arc<tidepool_toolchain::declaration_join::ExactDeclarationContext>>,
    ) -> Result<super::inspection::AdmittedInspectionWorld, SessionError> {
        residency.validate_for(self)?;
        use super::inspection::{
            AdmittedInspectionWorld, InspectionWorldBase, InspectionWorldInputs,
        };
        tidepool_toolchain::timing::record_host_work(
            tidepool_toolchain::timing::HostWorkCounter::ColdBootstrap,
            1,
        );
        let visible = self
            .bindings
            .iter_current_in(&self.scopes, scope)
            .into_iter()
            .filter(|(_, entry)| !hidden(entry.id))
            .collect::<Vec<_>>();
        // A generic source stub has no checked row. Refuse the whole captured
        // namespace before constructing bindings, including when a different
        // visible entry also lacks retained interface custody.
        if let Some((name, entry)) = visible
            .iter()
            .find(|(_, entry)| self.is_stub_module(entry.module))
        {
            return Err(SessionError::UnsupportedCompilerWorldBinding {
                binding: (*name).clone(),
                identity: entry.value.identity.clone(),
                id: entry.id,
                scope: entry.scope,
                module: entry.module,
            });
        }
        let mut bindings = Vec::with_capacity(visible.len());
        tidepool_toolchain::timing::record_host_work(
            tidepool_toolchain::timing::HostWorkCounter::ValueInterfaceCapture,
            1,
        );
        for (name, entry) in visible {
            tidepool_toolchain::timing::record_host_work(
                tidepool_toolchain::timing::HostWorkCounter::ReachableValueVisit,
                1,
            );
            let row = self
                .retained_checked_value_artifact(entry.module)
                .ok_or(SessionError::MissingRetainedValueInterface(entry.module))?;
            bindings.push(
                tidepool_toolchain::compiler_world::CompilerWorldBinding::from_checked_value(
                    &name.0,
                    &entry.value.identity,
                    entry.id,
                    entry.scope.0,
                    row.clone(),
                ),
            );
        }
        let bindings =
            tidepool_toolchain::compiler_world::VisibleWorldBindings::from_published_bindings(
                scope.0, bindings,
            )?;
        let lexical = self.capture_compiler_world_lexical_in(scope)?;
        Ok(AdmittedInspectionWorld {
            custody: super::inspection::InspectionWorldCustody {
                original_source: original_source.clone(),
                target: self.source_lease_in(scope)?,
                residency,
            },
            base: InspectionWorldBase {
                scope,
                key,
                binding_snapshot: Arc::new(
                    self.bindings
                        .scope_snapshot(self.scope_tree(), scope)
                        .map_err(SessionError::InvalidPublicBindingPromotion)?,
                ),
                owner: self.admission_owner().clone(),
                epoch: self.admission_owner().epoch(),
                source: Arc::new(source.clone()),
                original_source: super::inspection::InspectionWorldSourceObservation::new(
                    original_source,
                ),
                target: super::inspection::InspectionWorldLeaseObservation::new(
                    &self.source_lease_in(scope)?,
                ),
            },
            inputs: InspectionWorldInputs::Cold {
                completion: self
                    .lib()
                    .tips
                    .get(&scope)
                    .and_then(|tip| tip.inspection_world.completion()),
                primary,
                bindings,
                lexical,
            },
            observation: None,
        })
    }

    fn capture_compiler_world_lexical_in(
        &self,
        scope: ScopeId,
    ) -> Result<tidepool_toolchain::compiler_world::CompilerWorldLexicalSurface, SessionError> {
        use tidepool_toolchain::compiler_world::{
            CompilerWorldLexicalSurface, WorldDeclarationSelection,
        };
        let declaration =
            if let Some(projection) = self.lib().current_declaration_projection_in(scope) {
                Some(WorldDeclarationSelection::Joined(
                    projection.receipt().clone(),
                ))
            } else if let Some(joined) = self.lib().current_joined_declaration_in(scope) {
                Some(WorldDeclarationSelection::Joined(joined))
            } else if let Some(recovered) = self.lib().current_recovered_declaration_in(scope) {
                Some(WorldDeclarationSelection::Recovered(recovered))
            } else {
                if self.lib().current_module_in(scope).is_some() {
                    return Err(SessionError::UncertifiedCompilerWorldDeclaration(scope));
                }
                None
            };
        Ok(CompilerWorldLexicalSurface::from_scope_imports(
            self.lib().workbench_imports_in(scope).source_lines(),
            declaration,
            self.lib()
                .initial_facades_in(scope)
                .map(|selected| selected.shared_references())
                .unwrap_or_default(),
        )?)
    }

    pub(super) fn inspection_world_base_is_current(
        &self,
        base: &super::inspection::InspectionWorldBase,
        source: &super::GenerationArtifactReference,
        original_source: &Arc<super::RuntimeOriginalSource>,
    ) -> bool {
        Arc::ptr_eq(&base.owner, self.admission_owner())
            && base.epoch == self.admission_owner().epoch()
            && base.source.sha256() == source.sha256()
            && base.original_source.matches(original_source)
            && self
                .source_lease_in(base.scope)
                .is_ok_and(|lease| base.target.matches(&lease))
            && self.compile_view_key_in(base.scope).as_ref() == Some(&base.key)
    }

    /// Admit an already-issued World after exact binding-owner revalidation.
    /// Compiler inspection and cache pairing continue to require the saved key.
    pub(super) fn retained_world_base_is_current(
        &self,
        base: &super::inspection::InspectionWorldBase,
        source: &super::GenerationArtifactReference,
        original_source: &Arc<super::RuntimeOriginalSource>,
    ) -> Result<bool, SessionError> {
        if !Arc::ptr_eq(&base.owner, self.admission_owner())
            || base.epoch != self.admission_owner().epoch()
            || base.source.sha256() != source.sha256()
            || !base.original_source.matches(original_source)
            || !self
                .source_lease_in(base.scope)
                .is_ok_and(|lease| base.target.matches(&lease))
        {
            return Ok(false);
        }
        self.retained_world_key_is_current(base.scope, &base.key, &base.binding_snapshot)
    }

    pub(super) fn retained_world_key_is_current(
        &self,
        scope: ScopeId,
        issued_key: &CompileViewKey,
        issued_scope: &tidepool_codegen::binding_table::BindingScopeSnapshot,
    ) -> Result<bool, SessionError> {
        let Some(current) = self.compile_view_key_in(scope) else {
            return Ok(false);
        };
        if current == *issued_key {
            return Ok(true);
        }
        issued_key
            .matches_revalidated_bindings(&current, issued_scope, || {
                self.bindings.scope_snapshot(self.scope_tree(), scope)
            })
            .map_err(SessionError::InvalidPublicBindingPromotion)
    }

    pub(super) fn install_inspection_world_if_current<A>(
        &mut self,
        completed: &super::inspection::CompletedInspectionWorld<A>,
        source: &super::GenerationArtifactReference,
        original_source: &Arc<super::RuntimeOriginalSource>,
    ) -> bool {
        self.install_compiler_world_association_if_current(
            &completed.prepared.association,
            &completed.prepared.custody,
            &completed.cancellation,
            source,
            original_source,
        )
    }

    pub(super) fn consume_inspection_world_if_current<A>(
        &mut self,
        completed: &super::inspection::CompletedInspectionWorld<A>,
        source: &super::GenerationArtifactReference,
        original_source: &Arc<super::RuntimeOriginalSource>,
    ) -> bool {
        self.admit_compiler_world_association_if_current(
            &completed.prepared.association,
            &completed.prepared.custody,
            &completed.cancellation,
            source,
            original_source,
            super::admission::CompilerWorldAdmission::Observe,
        )
    }

    pub(super) fn install_compiler_world_association_if_current(
        &mut self,
        association: &Arc<super::inspection::InspectionWorldAssociation>,
        custody: &super::inspection::InspectionWorldCustody,
        cancellation: &crate::HostAdmissionCancellation,
        source: &super::GenerationArtifactReference,
        original_source: &Arc<super::RuntimeOriginalSource>,
    ) -> bool {
        self.admit_compiler_world_association_if_current(
            association,
            custody,
            cancellation,
            source,
            original_source,
            super::admission::CompilerWorldAdmission::Install,
        )
    }

    fn admit_compiler_world_association_if_current(
        &mut self,
        association: &Arc<super::inspection::InspectionWorldAssociation>,
        custody: &super::inspection::InspectionWorldCustody,
        cancellation: &crate::HostAdmissionCancellation,
        source: &super::GenerationArtifactReference,
        original_source: &Arc<super::RuntimeOriginalSource>,
        admission: super::admission::CompilerWorldAdmission,
    ) -> bool {
        // Terminal adoption takes lifecycle exclusion before source claims.
        // Keep this installation path in the same lock order.
        custody.target.with_compiler_world_admission(&association.world, admission, |install| {
            super::RuntimeOriginalSource::with_sources_and_targets(
                [custody.original_source.clone()],
                [custody.target.clone()],
                |sources, _| {
                    super::RuntimeSourceAdmission::with_open_admissions(
                        sources.iter().map(|source| source.source_admission()),
                        || {
                            if !association.base.original_source.matches(&custody.original_source)
                                || !association.base.target.matches(&custody.target)
                                || !Arc::ptr_eq(original_source, &custody.original_source)
                                || cancellation.checkpoint().is_err()
                                || !self.inspection_world_base_is_current(
                                    &association.base, source, original_source,
                                )
                            {
                                return false;
                            }
                            if install {
                                tracing::debug!(target: "exomonad_harness::timing",
                                    logical_world = ?association.world.logical_id(),
                                    source_sha256 = ?source.sha256(), scope = ?association.base.scope,
                                    "compiler world association installed");
                                self.lib_mut().tips.entry(association.base.scope).or_default()
                                    .inspection_world.install(association.clone());
                            }
                            true
                        },
                    )
                },
            ).unwrap_or(false)
        }).unwrap_or(false)
    }

    pub(super) fn with_current_compiler_world<T>(
        &self,
        completed: &super::CompletedCompilerWorld,
        publication: &super::RuntimeSourcePublicationView,
        action: impl FnOnce() -> T,
    ) -> Result<T, SessionError> {
        let association = &completed.association;
        completed.custody.target.with_compiler_world_admission(
            &association.world,
            super::admission::CompilerWorldAdmission::Install,
            |_| {
                publication.with_current(&completed.custody.target, || {
                    completed
                        .cancellation
                        .checkpoint()
                        .map_err(tidepool_toolchain::CompileError::from)?;
                    if !self.inspection_world_base_is_current(
                        &association.base,
                        &association.base.source,
                        &completed.custody.original_source,
                    ) || !association
                        .base
                        .original_source
                        .matches(&completed.custody.original_source)
                        || !association.base.target.matches(&completed.custody.target)
                        || !self
                            .lib()
                            .tips
                            .get(&association.base.scope)
                            .and_then(|state| state.inspection_world.live())
                            .is_some_and(|installed| Arc::ptr_eq(installed, association))
                    {
                        return Err(SessionError::WrongPublicManifestTicket);
                    }
                    Ok(action())
                })?
            },
        )?
    }

    /// Read mutation-owner facts without constructing a view or its digest.
    /// A missing stable witness requires a checked cold observation.
    pub(super) fn compile_view_key_in(&self, scope: ScopeId) -> Option<CompileViewKey> {
        tidepool_toolchain::timing::record_host_work(
            tidepool_toolchain::timing::HostWorkCounter::WorldKeyFactRead,
            1,
        );
        self.compile_view_key(
            self.lib.as_ref()?.scope_tip(scope),
            self.bindings.scope_witness(&self.scopes, scope)?,
            self.public_visibility_epochs
                .get(&scope)
                .copied()
                .unwrap_or(0),
        )
    }

    fn compile_view_key(
        &self,
        tip: Generation,
        bindings: BindingScopeWitness,
        public_epoch: u64,
    ) -> Option<CompileViewKey> {
        if self.compiler_input_revision == 0 {
            return None;
        }
        Some(CompileViewKey {
            library: self.lib.as_ref()?.compile_view_identity,
            tip,
            bindings,
            compiler_inputs: self.compiler_input_revision,
            public_epoch,
        })
    }

    pub(super) fn scoped_compile_view_in(&self, scope: ScopeId) -> Option<Arc<CachedCompileView>> {
        if !self.scopes.is_live(scope) {
            return None;
        }
        let lib = self.lib.as_ref()?;
        super::generation_lease::requested_end(self.val_gen(), 1).ok()?;
        let key = self.compile_view_key_in(scope);
        if let Some(key) = &key {
            if let Some(cached) = self
                .compile_views
                .lock()
                .get(&scope)
                .filter(|cached| cached.key.as_ref() == Some(key))
            {
                return Some(cached.clone());
            }
        }
        let view = self.build_scoped_compile_view(scope, lib);
        let cached = Arc::new(CachedCompileView {
            view,
            key,
            digest: std::sync::OnceLock::new(),
            #[cfg(test)]
            bytes_hashed: self.compile_view_bytes_hashed.clone(),
        });
        if cached.key.is_some() {
            self.compile_views.lock().insert(scope, cached.clone());
        }
        Some(cached)
    }

    fn build_scoped_compile_view(&self, scope: ScopeId, lib: &SessionLib) -> SessionCompileView {
        tidepool_toolchain::timing::record_host_work(
            tidepool_toolchain::timing::HostWorkCounter::CompileViewBuild,
            1,
        );
        let visible_entries = self
            .bindings
            .iter_current_in(&self.scopes, scope)
            .into_iter()
            .collect::<Vec<_>>();
        let visible_values = visible_entries
            .iter()
            .map(|(_, entry)| entry.module)
            .collect();
        // A generated interface can also carry unpublished helper binders.
        let mut grouped = HashMap::<SessionModule, Vec<String>>::new();
        for (name, entry) in &visible_entries {
            grouped
                .entry(entry.module)
                .or_default()
                .push(name.0.clone());
        }
        let visible_value_names = grouped.into_iter().collect();
        let reachable_values = self
            .bindings
            .scope_reachable_modules(&self.scopes, scope)
            .filter(|module| !self.is_stub_module(*module))
            .collect();
        let mut shadowing = lib
            .current_declarations_in(scope)
            .into_iter()
            .map(|(item, _)| item)
            .collect::<Vec<_>>();
        shadowing.extend(
            visible_entries
                .iter()
                .map(|(name, _)| super::ExportItem::Value {
                    name: name.0.clone(),
                }),
        );
        SessionCompileView {
            session: lib.session_id(),
            lexical_scope: scope,
            injected_values: Vec::new(),
            next_value_generation: self.val_gen().next(),
            request_context: None,
            projection: Arc::new(super::view::CompileViewProjection {
                root: PathBuf::from(lib.include_dir()),
                persistent_imports: self.workbench_imports_in(scope),
                library: lib.current_module_in(scope).map(|original| {
                    match lib.current_declaration_projection_in(scope) {
                        Some(projection) => super::view::CompileLibrary::Certified {
                            original,
                            projection,
                        },
                        None => match lib.current_recovered_declaration_in(scope) {
                            Some(evidence) => {
                                super::view::CompileLibrary::Recovered { original, evidence }
                            }
                            None => super::view::CompileLibrary::Source(original),
                        },
                    }
                }),
                visible_values,
                visible_value_names,
                reachable_values,
                shadowing,
                staged_hiding: Vec::new(),
                exact_context: lib.current_exact_context_in(scope),
            }),
        }
        .canonicalize()
    }

    /// Capture selected declaration heads from `scope` as an exact export
    /// surface. This is source/interface identity only; it acquires no live
    /// roots and creates no deployment registry entry.
    pub fn exact_exports_in(
        &self,
        scope: ScopeId,
        heads: &[&str],
    ) -> Result<ExactExportSurface, ExactExportError> {
        if !self.scopes.is_live(scope) {
            return Err(ExactExportError::DeadScope(scope));
        }
        let lib = self
            .lib
            .as_ref()
            .ok_or(ExactExportError::NoDeclarationPlane)?;
        lib.exact_exports_in(scope, heads)
    }

    pub fn exact_exports_in_namespace(
        &self,
        scope: ScopeId,
        namespace: tidepool_toolchain::declaration_join::ExportNamespace,
        heads: &[&str],
    ) -> Result<ExactExportSurface, ExactExportError> {
        if !self.scopes.is_live(scope) {
            return Err(ExactExportError::DeadScope(scope));
        }
        let lib = self
            .lib
            .as_ref()
            .ok_or(ExactExportError::NoDeclarationPlane)?;
        lib.exact_exports_in_namespace(scope, namespace, heads)
    }

    #[cfg(test)]
    pub(super) fn detach_library_for_test(&mut self) -> Option<SessionLib> {
        self.lib.take()
    }

    /// Directory for generated declarations, absent in a heap-only session.
    pub fn lib_include_dir(&self) -> Option<&Path> {
        self.lib.as_ref().map(|l| l.include_dir())
    }

    /// Define decl text(s) scoped against live session values: the current
    /// `Val.G<g>` per still-live name are imported unqualified, every live
    /// `Val.G<g>` is injected for validation. The persistent declaration environment analogue of GHCi
    /// seeing earlier bindings from a new top-level definition.
    pub fn define_scoped(
        &mut self,
        decl_texts: &[&str],
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
    ) -> Result<Generation, SessionError> {
        self.define_scoped_in(ScopeId::ROOT, decl_texts, settlement)
    }

    /// Scoped [`Self::define_scoped`]: append to `scope`'s own decl tip,
    /// validated against the value bindings VISIBLE at `scope` (its frame plus
    /// every ancestor's). `define_scoped(d) == define_scoped_in(ScopeId::ROOT,
    /// d)`.
    ///
    /// Injection stays the FULL live set — `--inject-val` only has to make the
    /// referenced `Val.G<g>` modules findable, and restricting it by scope
    /// would buy nothing while risking a missing module for a shadowed gen.
    /// Visibility is decided by the IMPORT list, which is scoped.
    pub fn define_scoped_in(
        &mut self,
        scope: ScopeId,
        decl_texts: &[&str],
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
    ) -> Result<Generation, SessionError> {
        self.define_scoped_with_imports_in(scope, decl_texts, &SourceImports::new(), settlement)
    }

    /// Scoped declaration commit with frontend-owned persistent imports.
    /// Trusted imports participate in this declaration but are not recorded as
    /// user-authored state; callers provide them again for later turns.
    pub fn define_scoped_with_imports_in(
        &mut self,
        scope: ScopeId,
        decl_texts: &[&str],
        external: &SourceImports,
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
    ) -> Result<Generation, SessionError> {
        self.commit_declarations_in(scope, decl_texts, external, settlement)
            .map(|receipt| receipt.generation)
    }

    /// The shared prefix of [`Self::stage_declarations_in`] and
    /// [`Self::render_declaration_candidate_in`]: the persistent imports a
    /// candidate compiles against and the exact live-value environment
    /// visible from `scope` once `receipt`'s names have taken over — the
    /// value plane's half of what makes a later `adopt` stale, alongside the
    /// declaration plane's own generation/tip check.
    pub(super) fn declaration_staging_context_in(
        &self,
        scope: ScopeId,
        receipt: &super::DeclarationReceipt,
        external: &SourceImports,
    ) -> Result<DeclarationStagingContext, SessionError> {
        if !self.scopes.is_live(scope) {
            return Err(SessionError::DeadScope(scope));
        }
        let mut persistent_imports = external.clone();
        persistent_imports.extend(&self.workbench_imports_in(scope));
        let replaced_names = receipt
            .items
            .iter()
            .flat_map(super::ExportItem::value_names)
            .collect::<Vec<_>>();
        let visible_entries = self.bindings.iter_current_in(&self.scopes, scope);
        let visible_values = visible_entries
            .iter()
            .map(|(_, entry)| (entry.id, entry.module.module_name()))
            .collect::<Vec<_>>();
        let import_modules = value_import_specs(
            visible_entries
                .iter()
                .filter(|(name, _)| {
                    !replaced_names
                        .iter()
                        .any(|replaced| replaced == &name.0.as_str())
                })
                .map(|(name, entry)| (name.0.clone(), entry.module)),
        );
        Ok((persistent_imports, import_modules, visible_values))
    }

    /// Render and validate the exact next declaration module against the
    /// actor's source layer without changing the live scope tip or binding
    /// store. Attached-v2 sessions first burn the module identity durably.
    pub fn stage_declarations_in(
        &mut self,
        scope: ScopeId,
        receipt: &super::DeclarationReceipt,
        external: &SourceImports,
        source_layer: &[PathBuf],
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
    ) -> Result<super::StagedDeclaration, SessionError> {
        self.admit_source_work_in(scope)?;
        let (persistent_imports, import_modules, visible_values) =
            self.declaration_staging_context_in(scope, receipt, external)?;
        #[allow(clippy::expect_used, reason = "decl plane present")]
        let live_modules = self.live_val_modules();
        let lib = self.lib.as_mut().expect("decl plane present");
        let candidate = lib
            .render_admitted_candidate_in(
                scope,
                &persistent_imports,
                receipt,
                &import_modules,
                &live_modules,
            )?
            .with_source_layer(source_layer);
        super::validate_declaration_candidate(candidate, &lib.root, settlement)
            .map(|staged| staged.with_visible_values(visible_values))
    }

    /// The pure half of a split cell preparation's declaration staging:
    /// render the next candidate module and capture the exact live-value
    /// environment it must still match at adopt time. Attached-v2 sessions
    /// reserve its identity durably before the candidate leaves the checkout;
    /// the render itself invokes no compiler. Pair with
    /// [`super::validate_declaration_candidate`] off-checkout (attach the
    /// returned `visible_values` to its `StagedDeclaration` via
    /// [`super::StagedDeclaration::with_visible_values`]) and
    /// [`Self::adopt_staged_declaration_in`] on a later checkout.
    pub fn render_declaration_candidate_in(
        &mut self,
        scope: ScopeId,
        receipt: &super::DeclarationReceipt,
        external: &SourceImports,
    ) -> Result<(DeclarationCandidateRender, Vec<(SessionVarId, String)>), SessionError> {
        if self.lib().durable_graph.is_some() {
            self.admit_source_work_in(scope)?;
        }
        let (persistent_imports, import_modules, visible_values) =
            self.declaration_staging_context_in(scope, receipt, external)?;
        #[allow(clippy::expect_used, reason = "decl plane present")]
        let live_modules = self.live_val_modules();
        let lib = self.lib.as_mut().expect("decl plane present");
        let candidate = lib.render_admitted_candidate_in(
            scope,
            &persistent_imports,
            receipt,
            &import_modules,
            &live_modules,
        )?;
        Ok((candidate, visible_values))
    }

    /// Adopt a declaration candidate which this session already rendered and
    /// validated. The opaque candidate carries its normalized source, imports,
    /// and declaration/value environment; this entry point only accepts it
    /// while that exact live environment still exists.
    pub fn adopt_staged_declaration_in(
        &mut self,
        staged: super::StagedDeclaration,
    ) -> Result<DeclarationPlaneCommit, SessionError> {
        self.adopt_staged_declaration_prepared(staged, |_, _, _, _, _| {
            Ok(|_: &mut super::SessionLib| {})
        })
    }

    /// Prepare the immutable World and runtime witness from the same binding
    /// delta that the declaration commit consumes. No compiler view is rebuilt.
    pub(super) fn adopt_staged_declaration_with_world_activation<
        A: FnOnce(&mut super::SessionLib),
    >(
        &mut self,
        staged: super::StagedDeclaration,
        prior: &super::PublicVisibilitySnapshot,
        prepare: impl FnOnce(
            CompileViewKey,
            super::PublicVisibilitySnapshot,
            Vec<(String, Option<WorldDeclarationVisibleBinding>)>,
        ) -> Result<A, SessionError>,
    ) -> Result<DeclarationPlaneCommit, SessionError> {
        self.adopt_staged_declaration_prepared(
            staged,
            |session, staged, origin, changes, next_epoch| {
                let scope = staged.scope();
                if prior.scope != scope
                    || session.public_visibility_snapshot_in(scope).as_ref() != Some(prior)
                {
                    return Err(SessionError::StaleStagedDeclaration);
                }
                let projected = session
                    .bindings
                    .prepared_declaration_projection(&session.scopes, origin, changes)
                    .map_err(SessionError::InvalidPublicBindingPromotion)?;
                let delta = projected
                    .visible_changes()
                    .map(|(name, entry)| {
                        let binding = entry
                            .map(
                                |entry| -> Result<WorldDeclarationVisibleBinding, SessionError> {
                                    let row = session
                                        .retained_checked_value_artifact(entry.module)
                                        .ok_or(SessionError::MissingRetainedValueInterface(
                                            entry.module,
                                        ))?;
                                    Ok(WorldDeclarationVisibleBinding {
                                        identity: entry.value.identity.clone(),
                                        id: entry.id,
                                        defining_scope: entry.scope.0,
                                        row: row.clone(),
                                    })
                                },
                            )
                            .transpose()?;
                        Ok((name.0.clone(), binding))
                    })
                    .collect::<Result<Vec<_>, SessionError>>()?;
                let mut visibility = prior.clone();
                visibility.epoch = next_epoch;
                visibility.declaration_tip = staged.generation;
                for (name, entry) in &delta {
                    match (
                        visibility
                            .bindings
                            .binary_search_by(|(existing, _)| existing.cmp(name)),
                        entry,
                    ) {
                        (Ok(index), Some(binding)) => visibility.bindings[index].1 = binding.id,
                        (Err(index), Some(binding)) => visibility
                            .bindings
                            .insert(index, (name.clone(), binding.id)),
                        (Ok(index), None) => {
                            visibility.bindings.remove(index);
                        }
                        (Err(_), None) => {}
                    }
                }
                let (bindings, snapshot) = projected
                    .into_scope_facts()
                    .map_err(SessionError::InvalidPublicBindingPromotion)?;
                let key = session
                    .compile_view_key(staged.generation, bindings, next_epoch)
                    .ok_or(SessionError::DeadScope(scope))?;
                visibility.source_selection = Arc::new(snapshot);
                prepare(key, visibility, delta)
            },
        )
    }

    fn adopt_staged_declaration_prepared<A: FnOnce(&mut super::SessionLib)>(
        &mut self,
        staged: super::StagedDeclaration,
        prepare: impl FnOnce(
            &Self,
            &super::StagedDeclaration,
            Option<&tidepool_codegen::binding_table::PreparedSourceOwnerOrigin>,
            &tidepool_codegen::binding_table::PreparedDeclarationBindingChanges,
            u64,
        ) -> Result<A, SessionError>,
    ) -> Result<DeclarationPlaneCommit, SessionError> {
        let mut timing = tidepool_toolchain::timing::InvocationTiming::start_scoped(
            "runtime.declaration_adoption.install",
            "prepare_binding_custody",
        );
        let result = (|| {
            let scope = staged.scope();
            self.admit_source_work_in(scope)?;
            if !self.scopes.is_live(scope) {
                return Err(SessionError::DeadScope(scope));
            }
            let next_epoch = self.prepare_public_visibility_advance(scope)?;
            let replaced_names = staged.replaced_value_names();
            let mut evicted_values: Vec<String> = self
                .bindings
                .iter_current_in(&self.scopes, scope)
                .into_iter()
                .filter(|(name, _)| replaced_names.iter().any(|replaced| replaced == &name.0))
                .map(|(name, _)| name.0.clone())
                .collect();
            evicted_values.sort();
            let visible_values = self
                .bindings
                .iter_current_in(&self.scopes, scope)
                .into_iter()
                .map(|(_, entry)| (entry.id, entry.module.module_name()))
                .collect::<Vec<_>>();
            let captured_values = visible_values
                .iter()
                .map(|(id, _)| id.var())
                .collect::<Vec<_>>();
            let items = staged.items().to_vec();
            let mut source_origin = staged
                .certified_authored
                .as_ref()
                .map(|certificate| {
                    self.bindings.prepare_source_owner_origin_in(
                        &self.scopes,
                        scope,
                        certificate.evidence.product().home_code_owner(),
                    )
                })
                .transpose()
                .map_err(SessionError::InvalidPublicBindingPromotion)?;
            // The accepted native body owns its complete retained-value closure,
            // including hidden dependencies that Haskell did not directly observe.
            let retained = staged
                .certified_authored
                .as_ref()
                .map(|certificate| {
                    let requirements = certificate
                        .projection
                        .receipt()
                        .native_binding_custody_requirements()?;
                    self.resolve_native_binding_custody(scope, &requirements)
                })
                .transpose()?;
            let retained_ids = retained.as_deref().unwrap_or(&[]);
            let binding_changes = match source_origin.as_mut() {
                Some(origin) => self
                    .bindings
                    .prepare_declaration_binding_changes_with_custody_in(
                        &self.scopes,
                        scope,
                        origin,
                        &captured_values,
                        &replaced_names,
                        retained_ids,
                    ),
                None if retained_ids.is_empty() => {
                    self.bindings.prepare_declaration_binding_changes_in(
                        scope,
                        &captured_values,
                        &replaced_names,
                    )
                }
                None => return Err(SessionError::StaleStagedDeclaration),
            }
            .map_err(SessionError::InvalidPublicBindingPromotion)?;
            self.public_visibility_epochs
                .try_reserve(1)
                .map_err(|error| SessionError::RecoveryManifest {
                    path: self.lib().root.clone(),
                    detail: error.to_string(),
                })?;
            timing.advance("prepare_world_activation");
            let activate = prepare(
                self,
                &staged,
                source_origin.as_ref(),
                &binding_changes,
                next_epoch,
            )?;
            timing.advance("admit_declaration");
            let reservation = self
                .bindings
                .reserve_declaration(&self.scopes, source_origin, binding_changes)
                .map_err(SessionError::InvalidPublicBindingPromotion)?;
            let machine = &mut self.machine;
            let epochs = &mut self.public_visibility_epochs;
            self.lib
                .as_mut()
                .ok_or(SessionError::StaleStagedDeclaration)?
                .admit_staged_declaration_in(staged, &visible_values, |lib, generation| {
                    let bindings = reservation.commit();
                    Self::settle_native_domain_retirements(bindings, machine.as_mut());
                    epochs.insert(scope, next_epoch);
                    activate(lib);
                    DeclarationPlaneCommit {
                        generation,
                        module: SessionModule::lib(generation),
                        items,
                        evicted_values,
                    }
                })
        })();
        timing.finish(result.is_ok());
        result
    }
    pub fn discard_staged_declaration(&self, staged: &super::StagedDeclaration) {
        if let Some(lib) = &self.lib {
            lib.discard_staged(staged);
        }
    }

    /// Retract `name` from the persistent declaration environment (its binding migrated to the
    /// binding store). No-op when `name` is not a current declaration head.
    pub fn retract(
        &mut self,
        name: &str,
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
    ) -> Result<(), SessionError> {
        self.retract_in(ScopeId::ROOT, name, settlement)
    }

    /// Scoped [`Self::retract`]: retract `name` from `scope`'s decl tip only.
    /// `retract(n) == retract_in(ScopeId::ROOT, n)`.
    ///
    /// A name lives in at most one store per scope, so a child binding
    /// `helper` must not retract the parent's persistent declaration environment
    /// `helper` — the parent's name is still the parent's, and nothing ever
    /// walks downward.
    pub fn retract_in(
        &mut self,
        scope: ScopeId,
        name: &str,
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
    ) -> Result<(), SessionError> {
        self.retract_many_in(scope, &[name.to_string()], settlement)
    }

    /// Retract current declaration heads in one generation while retaining
    /// their authored source origins in this scope's source-instance environment.
    /// Names without a current declaration head are ignored.
    pub fn retract_many_in(
        &mut self,
        scope: ScopeId,
        names: &[String],
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
    ) -> Result<(), SessionError> {
        self.retract_heads_in(scope, names, None, settlement)
    }

    /// Retract a set of declaration heads through one durable declaration
    /// generation. Used by set materialization so a later name cannot fail
    /// after an earlier name has already entered the persistent binding store.
    fn retract_value_heads_in(
        &mut self,
        scope: ScopeId,
        names: &[String],
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
    ) -> Result<(), SessionError> {
        self.retract_heads_in(
            scope,
            names,
            Some(tidepool_toolchain::declaration_join::ExportNamespace::Value),
            settlement,
        )
    }

    fn retract_heads_in(
        &mut self,
        scope: ScopeId,
        names: &[String],
        namespace: Option<tidepool_toolchain::declaration_join::ExportNamespace>,
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
    ) -> Result<(), SessionError> {
        self.admit_source_work_in(scope)?;

        if !self.scopes.is_live(scope) {
            return Err(SessionError::DeadScope(scope));
        }
        let Some(lib) = self.lib.as_mut() else {
            return Ok(());
        };
        if let Some(staged) = lib.prepare_retraction_in(scope, names, namespace, settlement)? {
            let visible_values = self
                .bindings
                .iter_current_in(&self.scopes, scope)
                .into_iter()
                .map(|(_, entry)| (entry.id, entry.module.module_name()))
                .collect();
            self.adopt_staged_declaration_in(staged.with_visible_values(visible_values))?;
        }
        Ok(())
    }

    // -- scopes --------------------------------------------------------------

    /// Mint a fresh child scope of `parent`. `None` if `parent` is not live
    /// (never minted, or already retired) — a scope is never born under a dead
    /// ancestor.
    ///
    /// This is also where both stores freeze the new scope's inherited
    /// environment. The persistent declaration environment captures its parent's generation;
    /// the binding store captures an immutable name-to-value tip with root
    /// leases. Capturing both here prevents parent or sibling progress between
    /// mint and first use from leaking into the child.
    pub fn mint_scope(&mut self, parent: ScopeId) -> Option<ScopeId> {
        let child = self.scopes.mint_child(parent)?;
        self.inherit_source_admission(parent, child);
        if let Some(lib) = self.lib.as_mut() {
            let inherited = lib.scope_tip(parent);
            lib.seed_scope(child, inherited);
            lib.inherit_source_context(parent, child);
        }
        self.bindings.seed_scope(&self.scopes, parent, child);
        Some(child)
    }

    /// Capture the exact declaration and value environment in an independent
    /// lexical root. It may outlive the actor whose scope supplied the view.
    /// Value leases include shadowed ancestor generations used by inherited
    /// declaration modules; no heap objects are copied or forced.
    pub fn mint_detached_scope(&mut self, parent: ScopeId) -> Option<ScopeId> {
        self.mint_detached_scope_with_selection(parent, None).ok()
    }

    pub(super) fn mint_world_execution_scope(
        &mut self,
        parent: ScopeId,
        admitted: &tidepool_codegen::binding_table::BindingScopeSnapshot,
    ) -> Result<ScopeId, SessionError> {
        self.mint_detached_scope_with_selection(parent, Some(admitted))
    }

    fn mint_detached_scope_with_selection(
        &mut self,
        parent: ScopeId,
        admitted: Option<&tidepool_codegen::binding_table::BindingScopeSnapshot>,
    ) -> Result<ScopeId, SessionError> {
        if !self.scopes.is_live(parent) {
            return Err(SessionError::DeadScope(parent));
        }
        let root = self.scopes.mint_isolated();
        self.inherit_source_admission(parent, root);
        if let Some(lib) = self.lib.as_mut() {
            let inherited = lib.scope_tip(parent);
            lib.seed_scope(root, inherited);
            lib.inherit_source_context(parent, root);
        }
        let seeded = match admitted {
            Some(admitted) => {
                self.bindings
                    .seed_world_execution_scope(&self.scopes, parent, root, admitted)
            }
            None => Ok(self
                .bindings
                .seed_detached_scope(&self.scopes, parent, root)),
        };
        if let Err(error) = seeded {
            self.retire_scope(root);
            return Err(SessionError::InvalidPublicBindingPromotion(error));
        }
        Ok(root)
    }

    /// Keep closure dependencies from an explicitly imported authored entry
    /// while its branch runs in another captured environment.
    pub fn retain_scope_dependencies(&mut self, source: ScopeId, target: ScopeId) -> bool {
        self.bindings
            .retain_scope_dependencies(&self.scopes, source, target)
    }

    /// The immutable inherited value-binding tip captured for `scope`.
    #[must_use]
    pub fn binding_tip_id(&self, scope: ScopeId) -> Option<BindingTipId> {
        self.bindings.tip_id(scope)
    }

    /// Mint a fresh lexical root with an empty declaration and value view.
    ///
    /// This is the fresh-actor boundary: unlike [`Self::mint_scope`], it does
    /// not seed a declaration tip from another scope and its binding lookup
    /// chain never reaches [`ScopeId::ROOT`]. Exact program-image facades are
    /// added later as explicit source imports rather than ambient ancestry.
    pub fn mint_isolated_scope(&mut self) -> ScopeId {
        let scope = self.scopes.mint_isolated();
        if let Some(lib) = self.lib.as_mut() {
            // A durable first declaration needs a live destination even when
            // the notebook starts with no inherited declarations or facades.
            lib.seed_scope(scope, Generation(0));
        }
        scope
    }
    /// Issue the scope's one retiring owner; all retained uses clone this Arc.
    pub fn mint_isolated_scope_with_lease(
        &mut self,
    ) -> Result<Arc<super::RuntimeLexicalScopeLease>, SessionError> {
        self.reap_admission_leases();
        let scope = self.mint_isolated_scope();
        self.prepared_lexical_scope_lease(scope)
    }

    /// Replacement notebook issuance keeps external prerequisites while giving
    /// the new notebook its own gate. The old notebook is not a prerequisite.
    pub fn mint_notebook_scope_with_lease(
        &mut self,
        prerequisite: Option<Arc<super::RuntimeLexicalScopeLease>>,
    ) -> Result<Arc<super::RuntimeLexicalScopeLease>, SessionError> {
        if let Some(prerequisite) = &prerequisite {
            prerequisite.validate_lexical_issuer()?;
        }
        self.reap_admission_leases();
        let scope = self.mint_isolated_scope();
        self.prepared_lexical_scope_lease_with_source(scope, prerequisite)
    }
    /// Preserve the exact initialized notebook, including captured ancestry.
    /// Canonical lease issuance prevents independent retirement owners.
    pub fn adopt_initial_notebook_scope(
        &mut self,
        scope: ScopeId,
    ) -> Result<Arc<super::RuntimeLexicalScopeLease>, SessionError> {
        self.reap_admission_leases();
        if scope == ScopeId::ROOT {
            return Err(SessionError::WrongPublicManifestTicket);
        }
        self.prepared_lexical_scope_lease(scope)
    }

    pub fn adopt_initial_notebook_scope_with_source(
        &mut self,
        scope: ScopeId,
        prerequisite: Option<Arc<super::RuntimeLexicalScopeLease>>,
    ) -> Result<Arc<super::RuntimeLexicalScopeLease>, SessionError> {
        if let Some(prerequisite) = &prerequisite {
            prerequisite.validate_lexical_issuer()?;
        }
        self.reap_admission_leases();
        if scope == ScopeId::ROOT {
            return Err(SessionError::WrongPublicManifestTicket);
        }
        self.prepared_notebook_scope_lease(scope, prerequisite)
    }

    /// Select the actual captured facade owners once, before the notebook's
    /// first World or durable public surface. Repeating the same selection is
    /// harmless; another selection requires a fresh notebook scope.
    pub fn adopt_initial_notebook_facades(
        &mut self,
        scope: ScopeId,
        projections: Vec<Arc<super::CertifiedDeclarationProjection>>,
    ) -> Result<(), SessionError> {
        if !self.scopes.is_live(scope) {
            return Err(SessionError::DeadScope(scope));
        }
        if scope == ScopeId::ROOT {
            return Err(SessionError::WrongPublicManifestTicket);
        }
        let selected = super::lexical_projection::InitialDeclarationFacades::select(&projections)?;
        if let Some(state) = self.lib().tips.get(&scope) {
            if let Some(existing) = &state.initial_facades {
                return if existing == &selected {
                    super::lexical_projection::InitialDeclarationFacades::recover(
                        state.exact_context.as_ref().map(|context| context.exact()),
                        existing.references().to_vec(),
                    )?;
                    Ok(())
                } else {
                    Err(SessionError::InitialNotebookFacadesChanged)
                };
            }
            if state.inspection_world.live().is_some() {
                return Err(SessionError::InitialNotebookFacadesChanged);
            }
        }
        if self
            .lib()
            .durable_public_scopes
            .values()
            .any(|candidate| *candidate == scope)
        {
            return Err(SessionError::InitialNotebookFacadesChanged);
        }
        let mut composed = self
            .lib()
            .current_exact_context_in(scope)
            .as_deref()
            .cloned()
            .unwrap_or_else(tidepool_toolchain::declaration_join::ExactDeclarationContext::empty);
        for projection in projections {
            composed = composed.admit_publication(projection.composition())?;
        }
        let composed = Arc::new(composed);
        super::lexical_projection::InitialDeclarationFacades::recover(
            Some(&composed),
            selected.references().to_vec(),
        )?;
        let epoch = self.prepare_public_visibility_advance(scope)?;
        let state = self.lib_mut().tips.entry(scope).or_default();
        if !selected.references().is_empty() {
            state.exact_context = Some(super::recovery::ScopedCompilerContext::new(composed));
        }
        state.initial_facades = Some(selected);
        self.commit_public_visibility_advance(scope, epoch);
        Ok(())
    }

    /// The session's one scope forest — read by both stores for their lookup
    /// walks. There is no `_mut` sibling on purpose: minting and retiring are
    /// the only writes, and both go through this type so the binding store's
    /// frames and roots are released in the same step as the tree edge.
    pub fn scope_tree(&self) -> &ScopeTree {
        &self.scopes
    }

    #[cfg(test)]
    pub(super) fn exhaust_next_scope_public_visibility_budget(
        &mut self,
        remaining: u64,
    ) -> ScopeId {
        // Predict only an unissued numeric ID. The real issuer must mint this
        // exact scope next; no live key or authority may be refreshed here.
        let anticipated = self.scopes.clone().mint_isolated();
        assert!(!self.scopes.is_live(anticipated));
        assert!(!self.public_visibility_epochs.contains_key(&anticipated));
        self.public_visibility_epochs
            .insert(anticipated, u64::MAX.checked_sub(remaining).unwrap());
        anticipated
    }

    pub(super) fn advance_public_visibility(&mut self, scope: ScopeId) {
        let next = self
            .prepare_public_visibility_advance(scope)
            .expect("public visibility epoch exhausted");
        self.public_visibility_epochs.insert(scope, next);
    }

    /// Reserve map capacity and check exhaustion before an authoritative
    /// manifest rename. Finalization only updates this existing entry.
    pub(super) fn prepare_public_visibility_advance(
        &mut self,
        scope: ScopeId,
    ) -> Result<u64, SessionError> {
        self.checked_public_visibility_after(scope, 1)
    }

    pub(super) fn ensure_public_visibility_capacity(
        &mut self,
        scope: ScopeId,
        advances: u64,
    ) -> Result<(), SessionError> {
        self.checked_public_visibility_after(scope, advances)
            .map(|_| ())
    }

    fn checked_public_visibility_after(
        &mut self,
        scope: ScopeId,
        advances: u64,
    ) -> Result<u64, SessionError> {
        let path = self
            .lib
            .as_ref()
            .map_or_else(PathBuf::new, |lib| lib.root.clone());
        self.public_visibility_epochs
            .entry(scope)
            .or_default()
            .checked_add(advances)
            .ok_or_else(|| SessionError::RecoveryManifest {
                path,
                detail: "public visibility epoch exhausted".into(),
            })
    }

    pub(super) fn commit_public_visibility_advance(&mut self, scope: ScopeId, epoch: u64) {
        self.public_visibility_epochs.insert(scope, epoch);
    }

    /// Full internal identity of the paired lexical view. Observation may
    /// filter host names, but those filters never authorize publication.
    pub fn public_visibility_snapshot_in(
        &self,
        scope: ScopeId,
    ) -> Option<super::PublicVisibilitySnapshot> {
        if !self.scopes.is_live(scope) {
            return None;
        }
        let lib = self.lib.as_ref()?;
        let source_selection = self.bindings.scope_snapshot(&self.scopes, scope).ok()?;
        let bindings = self
            .bindings
            .iter_current_in(&self.scopes, scope)
            .into_iter()
            .map(|(name, entry)| (name.0.clone(), entry.id))
            .collect();
        let source_instances = self.bindings.source_instance_keys_in(&self.scopes, scope);
        #[cfg(test)]
        VISIBILITY_SNAPSHOTS.set(VISIBILITY_SNAPSHOTS.get() + 1);
        Some(super::PublicVisibilitySnapshot {
            scope,
            epoch: self
                .public_visibility_epochs
                .get(&scope)
                .copied()
                .unwrap_or(0),
            declaration_tip: lib.scope_tip(scope),
            machine_incarnation: self.machine_incarnation,
            bindings,
            source_instances,
            source_selection: Arc::new(source_selection),
        })
    }

    /// Merge the two sorted custody sets against the resident facts. Only
    /// changed rows need owned binder strings. Every physical lease is still
    /// observed from the machine, including rows present in the prior map.
    pub(super) fn recovery_source_instances(
        &self,
        previous: Option<&super::recovery::RecoveryPublicSurface>,
        public: &[SourceLeaseKey],
        promoted: &[SourceLeaseKey],
    ) -> Result<super::recovery::RecoverySourceInstances, SessionError> {
        use super::recovery::RecoveryPublicSourceInstance;
        let baseline = previous
            .map(|surface| surface.source_instances.clone())
            .unwrap_or_default();
        let mut next = baseline.clone();
        let mut old = baseline.keys().peekable();
        let mut public = public.iter().peekable();
        let mut promoted = promoted.iter().peekable();
        let keys = std::iter::from_fn(|| match (public.peek(), promoted.peek()) {
            (Some(a), Some(b)) if a == b => {
                promoted.next();
                public.next()
            }
            (Some(a), Some(b)) if a > b => promoted.next(),
            (Some(_), _) => public.next(),
            (None, _) => promoted.next(),
        });
        for key in keys {
            let incarnation =
                self.machine_incarnation
                    .ok_or_else(|| SessionError::RecoveryManifest {
                        path: self.lib().root.clone(),
                        detail: "native source lease has no owning machine incarnation".into(),
                    })?;
            let lease = self.bindings.native_instance(key).ok_or_else(|| {
                SessionError::RecoveryManifest {
                    path: self.lib().root.clone(),
                    detail: "native instance observation lost its physical custody owner".into(),
                }
            })?;
            let coordinate = (incarnation.0, key.instance.raw(), key.value.0);
            let mut matched = false;
            while let Some(row) = old.next_if(|row| row.coordinate() <= coordinate) {
                if row.coordinate() == coordinate && row.binding.matches_lease(lease) {
                    matched = true;
                } else {
                    next.remove(row);
                }
            }
            if !matched {
                next.insert(
                    RecoveryPublicSourceInstance {
                        machine_incarnation: incarnation.0,
                        instance: key.instance.raw(),
                        value: key.value.0,
                        binding: super::recovery::RecoveryNativeBinding::from_lease(lease),
                    },
                    (),
                );
            }
        }
        for row in old {
            next.remove(row);
        }
        Ok(next)
    }

    /// Admit one exact actor incarnation as the durable public owner of a
    /// minted lexical scope. The scope forest is the liveness authority;
    /// SessionLib only records the checked owner-to-scope association.
    pub fn bind_durable_public_scope(
        &mut self,
        owner: RecoveryPublicOwner,
        scope: ScopeId,
    ) -> Result<(), SessionError> {
        if !self.scopes.is_live(scope) {
            return Err(SessionError::DeadScope(scope));
        }
        self.lib
            .as_mut()
            .ok_or(SessionError::MissingDeclarationLibrary)?
            .bind_durable_public_scope(owner, scope)
    }

    /// Remint one persisted exact actor incarnation's public declaration scope.
    /// Heap bindings and mutable source instances are deliberately absent; the
    /// durable winning names remain loss metadata and never reveal old values.
    pub fn recover_public_scope(
        &mut self,
        owner: &RecoveryPublicOwner,
    ) -> Result<ScopeId, SessionError> {
        let lib = self
            .lib
            .as_ref()
            .ok_or(SessionError::MissingDeclarationLibrary)?;
        if !lib.validate_recovered_public_owner(owner)? {
            return Err(SessionError::WrongPublicManifestTicket);
        }
        let state = lib
            .durable_graph
            .as_ref()
            .ok_or_else(|| SessionError::RecoveryManifest {
                path: lib.root.clone(),
                detail: "exact recovery graph is not attached".into(),
            })?;
        if lib.durable_public_scopes.contains_key(owner) {
            return Err(SessionError::RecoveryManifest {
                path: state.path.clone(),
                detail: "persisted public owner already has a live scope".into(),
            });
        }
        let surface = state
            .graph
            .public_surfaces()
            .find(|surface| &surface.owner == owner)
            .ok_or_else(|| SessionError::RecoveryManifest {
                path: state.path.clone(),
                detail: "persisted public owner path or incarnation does not match".into(),
            })?;
        let generation = surface.declaration_root.unwrap_or(Generation(0));
        let epoch = surface.epoch;
        let recovered_context = lib.recovered_public_compiler_context(owner)?;
        let initial_facades = surface
            .initial_facades
            .clone()
            .map(|references| {
                super::lexical_projection::InitialDeclarationFacades::recover(
                    recovered_context.as_ref().map(|context| context.exact()),
                    references,
                )
            })
            .transpose()?;
        let published_sources = recovered_context
            .as_ref()
            .map(|context| context.exact().published_source_original_selections())
            .transpose()?
            .unwrap_or_default();
        if generation != Generation(0)
            && (recovered_context.is_none() || lib.log.recovered_at(generation).is_none())
        {
            return Err(SessionError::RecoveryManifest {
                path: state.path.clone(),
                detail: "persisted declaration root lacks its exact public compiler selection"
                    .into(),
            });
        }
        let scope = self.mint_isolated_scope();
        let lib = self.lib.as_mut().expect("declaration library checked");
        lib.tips.insert(
            scope,
            super::ScopeDeclarationState {
                tip: generation,
                exact_context: recovered_context,
                published_sources,
                native_sources: Default::default(),
                inspection_world: Default::default(),
                initial_facades,
            },
        );
        if let Err(error) = lib.bind_durable_public_scope(owner.clone(), scope) {
            self.retire_scope(scope);
            return Err(error);
        }
        self.public_visibility_epochs.insert(scope, epoch);
        Ok(scope)
    }

    pub fn validate_recovered_public_owner(
        &self,
        owner: &RecoveryPublicOwner,
    ) -> Result<bool, SessionError> {
        self.lib
            .as_ref()
            .ok_or(SessionError::MissingDeclarationLibrary)?
            .validate_recovered_public_owner(owner)
    }

    /// Freeze the actual native dependencies of the host's fresh root driver
    /// before admitting its actor. This does not authorize an actor or a
    /// transfer; the retained run owner and actor-journal proof remain required.
    pub fn seal_recovery_initialization_scope(
        &mut self,
        scope: ScopeId,
    ) -> Result<(), SessionError> {
        use super::RecoveryInitializationFailure as Failure;
        let snapshot = self
            .public_visibility_snapshot_in(scope)
            .ok_or(SessionError::DeadScope(scope))?;
        self.validate_fresh_recovery_scope(&snapshot)?;
        let state = self
            .lib()
            .durable_graph
            .as_ref()
            .ok_or(SessionError::WrongPublicManifestTicket)?;
        let manifest_owner = state
            .owner
            .as_ref()
            .ok_or(SessionError::WrongPublicManifestTicket)?;
        manifest_owner.validate_owner()?;
        state
            .store
            .ensure_ready()
            .map_err(|error| SessionError::RecoveryStore(Box::new(error)))?;
        if !self.lib().durable_public_scopes.is_empty() {
            return Err(SessionError::InvalidRecoveryInitialization {
                scope,
                reason: Failure::ExistingPublicOwner,
            });
        }
        let sources = self.bindings.source_instances_in(&self.scopes, scope);
        self.validate_recovery_native_dependencies(scope, &sources)?;
        if self.recovery_initialization.is_some() {
            return self.validate_recovery_initialization(&snapshot);
        }
        self.recovery_initialization = Some(RecoveryInitialization {
            library: self.lib().compile_view_identity,
            manifest_owner: Arc::clone(manifest_owner),
            scope,
            owner_epoch: self.admission_owner().epoch(),
            machine_incarnation: self.machine_incarnation,
            sources,
        });
        Ok(())
    }

    fn validate_fresh_recovery_scope(
        &self,
        snapshot: &super::PublicVisibilitySnapshot,
    ) -> Result<(), SessionError> {
        use super::RecoveryInitializationFailure as Failure;
        let retained_values = self
            .bindings
            .scope_reachable_binding_ids(&self.scopes, snapshot.scope)
            .len();
        let reason = if snapshot.scope == ScopeId::ROOT {
            Some(Failure::RootScope)
        } else if snapshot.declaration_tip != Generation(0) {
            Some(Failure::DeclarationTip(snapshot.declaration_tip))
        } else if !snapshot.bindings.is_empty() {
            Some(Failure::ValueBindings(snapshot.bindings.len()))
        } else if retained_values != 0 {
            Some(Failure::RetainedValueBindings(retained_values))
        } else {
            None
        };
        match reason {
            Some(reason) => Err(SessionError::InvalidRecoveryInitialization {
                scope: snapshot.scope,
                reason,
            }),
            None => Ok(()),
        }
    }

    fn validate_recovery_native_dependencies(
        &self,
        scope: ScopeId,
        sources: &[NativeInstanceLease],
    ) -> Result<(), SessionError> {
        if !sources.is_empty()
            && (self.machine_incarnation.is_none()
                || self.machine.as_ref().is_none_or(|engine| {
                    sources.iter().any(|source| {
                        engine.prepared_handle_of(source.handle().raw()) != Some(source.handle())
                    })
                }))
        {
            return Err(SessionError::InvalidRecoveryInitialization {
                scope,
                reason: super::RecoveryInitializationFailure::UnavailableNativeDependency,
            });
        }
        Ok(())
    }

    fn validate_recovery_initialization(
        &self,
        snapshot: &super::PublicVisibilitySnapshot,
    ) -> Result<(), SessionError> {
        use super::RecoveryInitializationFailure as Failure;
        let fail = |reason| SessionError::InvalidRecoveryInitialization {
            scope: snapshot.scope,
            reason,
        };
        let Some(initialization) = &self.recovery_initialization else {
            return if snapshot.source_instances.is_empty() {
                Ok(())
            } else {
                Err(fail(Failure::MissingSeal))
            };
        };
        if initialization.library != self.lib().compile_view_identity
            || self
                .lib()
                .durable_graph
                .as_ref()
                .and_then(|graph| graph.owner.as_ref())
                .is_none_or(|owner| !Arc::ptr_eq(owner, &initialization.manifest_owner))
            || initialization.scope != snapshot.scope
            || initialization.owner_epoch != self.admission_owner().epoch()
            || initialization.machine_incarnation != self.machine_incarnation
        {
            return Err(fail(Failure::ForeignSeal));
        }
        let sources = self
            .bindings
            .source_instances_in(&self.scopes, snapshot.scope);
        if sources.len() != initialization.sources.len()
            || sources
                .iter()
                .zip(&initialization.sources)
                .any(|(current, original)| {
                    current.instance() != original.instance()
                        || current.export() != original.export()
                        || current.handle() != original.handle()
                        || current.binding_key() != original.binding_key()
                        || current.value() != original.value()
                        || current.entry_signature() != original.entry_signature()
                })
        {
            return Err(fail(Failure::ChangedNativeDependencies));
        }
        self.validate_recovery_native_dependencies(snapshot.scope, &initialization.sources)
    }

    /// Publish an exact captured public surface before admitting execution.
    pub fn initialize_durable_public_scope(
        &mut self,
        owner: RecoveryPublicOwner,
        target: ScopeId,
    ) -> Result<PublicManifestCommit, SessionError> {
        self.initialize_durable_public_scope_with_readiness(owner, target)
            .map(super::DurablePublicOwnerPublication::into_manifest_commit)
    }

    pub fn initialize_durable_public_scope_with_readiness(
        &mut self,
        owner: RecoveryPublicOwner,
        target: ScopeId,
    ) -> Result<super::DurablePublicOwnerPublication, SessionError> {
        let snapshot = self
            .public_visibility_snapshot_in(target)
            .ok_or(SessionError::DeadScope(target))?;
        if target == ScopeId::ROOT {
            return Err(SessionError::WrongPublicManifestTicket);
        }
        let lib = self.lib();
        let state = lib
            .durable_graph
            .as_ref()
            .ok_or(SessionError::WrongPublicManifestTicket)?;
        state
            .owner
            .as_ref()
            .ok_or(SessionError::WrongPublicManifestTicket)?
            .validate_owner()?;
        state
            .store
            .ensure_ready()
            .map_err(|e| SessionError::RecoveryStore(Box::new(e)))?;
        if lib
            .durable_public_scopes
            .get(&owner)
            .is_some_and(|scope| *scope != target)
            || lib
                .durable_public_scopes
                .iter()
                .any(|(other, scope)| other != &owner && *scope == target)
            || snapshot.declaration_tip.0 > 0
                && (state
                    .graph
                    .node(snapshot.declaration_tip)
                    .map_err(|e| super::recovery::graph_error(&state.path, e))?
                    .is_none()
                    || lib
                        .log
                        .joined_context_at(snapshot.declaration_tip)
                        .is_none())
        {
            return Err(SessionError::WrongPublicManifestTicket);
        }
        let previous = state
            .graph
            .surface(&owner)
            .map_err(|e| super::recovery::graph_error(&state.path, e))?;
        let scoped_context = lib.current_scoped_compiler_context_in(target);
        let (graph, context) = super::recovery_hydration::stage_public_compiler_context(
            &state.graph,
            &state.artifact_root,
            scoped_context.as_ref(),
            previous.as_ref().and_then(|s| s.context_root.as_ref()),
        )?;
        let context_root = context.as_ref().map(|context| context.root().clone());
        let installing_context = context
            .as_ref()
            .map(|context| super::recovery::ScopedCompilerContext::new(context.exact().clone()));
        let sources =
            self.recovery_source_instances(previous.as_deref(), &snapshot.source_instances, &[])?;
        let mut surface = previous
            .as_ref()
            .map(|s| (**s).clone())
            .unwrap_or_else(|| super::recovery::RecoveryPublicSurface::empty(owner.clone()));
        surface.set_live_visibility(lib.id, &snapshot.bindings, &[], sources);
        surface.declaration_root =
            (snapshot.declaration_tip.0 > 0).then_some(snapshot.declaration_tip);
        surface.context_root = context_root;
        surface.initial_facades = lib
            .initial_facades_in(target)
            .map(|selected| selected.references().to_vec());
        if let Some(previous) = previous {
            if lib.durable_public_scopes.get(&owner) != Some(&target)
                || surface.declaration_root != previous.declaration_root
                || snapshot.epoch != previous.epoch
                || surface.bindings != previous.bindings
                || surface.source_instances != previous.source_instances
                || surface.context_root != previous.context_root
                || surface.initial_facades != previous.initial_facades
            {
                return Err(SessionError::WrongPublicManifestTicket);
            }
            return Ok(super::DurablePublicOwnerPublication::Committed(
                self.prepare_durable_public_readiness(
                    &owner,
                    target,
                    self.admission_owner().epoch(),
                ),
            ));
        }
        surface.epoch = snapshot
            .epoch
            .checked_add(1)
            .ok_or(SessionError::WrongPublicManifestTicket)?;
        let next_epoch = surface.epoch;
        let mut candidate = graph.candidate();
        candidate
            .replace_surface(surface)
            .map_err(|e| super::recovery::graph_error(&state.path, e))?;
        let staged = candidate
            .prepare(state.store_revision, state.allocation_ceiling)
            .and_then(|staged| staged.with_compiler_context(context))
            .map_err(|e| super::recovery::graph_error(&state.path, e))?;
        let readiness =
            self.prepare_durable_public_readiness(&owner, target, self.admission_owner().epoch());
        let mut public_scopes = lib.durable_public_scopes.clone();
        public_scopes.insert(owner, target);
        let mut tips = lib.tips.clone();
        tips.insert(
            target,
            super::ScopeDeclarationState {
                tip: snapshot.declaration_tip,
                exact_context: installing_context,
                published_sources: lib.published_source_selections_in(target).to_vec(),
                native_sources: lib
                    .tips
                    .get(&target)
                    .map(|tip| tip.native_sources.clone())
                    .unwrap_or_default(),
                inspection_world: lib
                    .tips
                    .get(&target)
                    .map(|tip| tip.inspection_world.evicted())
                    .unwrap_or_default(),
                initial_facades: lib.initial_facades_in(target).cloned(),
            },
        );
        self.public_visibility_epochs.try_reserve(1).map_err(|e| {
            SessionError::RecoveryManifest {
                path: self.lib().root.clone(),
                detail: e.to_string(),
            }
        })?;
        let outcome = match staged.commit() {
            super::StoreDisposition::Committed((graph, receipt)) => {
                let lib = self.lib_mut();
                lib.install_committed_recovery_graph(graph, receipt.state().clone());
                lib.durable_public_scopes = public_scopes;
                lib.tips = tips;
                self.public_visibility_epochs.insert(target, next_epoch);
                self.recovery_initialization = None;
                match receipt.installed_blocking() {
                    Ok(context) => {
                        // Native graph, scope and epoch installation precedes acknowledgement.
                        // Promotion only replaces this already installed exact compiler owner.
                        self.lib_mut()
                            .tips
                            .get_mut(&target)
                            .expect("public scope installed before acknowledgement")
                            .exact_context = context;
                        super::StoreDisposition::Committed(readiness)
                    }
                    Err(error) => super::StoreDisposition::RecoveryRequired(error),
                }
            }
            super::StoreDisposition::Refused(error) => super::StoreDisposition::Refused(error),
            super::StoreDisposition::RecoveryRequired(error) => {
                super::StoreDisposition::RecoveryRequired(error)
            }
        };
        Ok(super::durable_owner_disposition(outcome))
    }

    /// Transfer only owner/epoch; immutable content and allocation identity stay fixed.
    pub fn transfer_recovered_public_owner(
        &mut self,
        predecessor: &RecoveryPublicOwner,
        successor: RecoveryPublicOwner,
        target: ScopeId,
        authority: Arc<dyn super::RecoverySuccessorAuthority>,
    ) -> Result<PublicManifestCommit, SessionError> {
        self.transfer_recovered_public_owner_with_readiness(
            predecessor,
            successor,
            target,
            authority,
        )
        .map(super::DurablePublicOwnerPublication::into_manifest_commit)
    }

    pub fn transfer_recovered_public_owner_with_readiness(
        &mut self,
        predecessor: &RecoveryPublicOwner,
        successor: RecoveryPublicOwner,
        target: ScopeId,
        authority: Arc<dyn super::RecoverySuccessorAuthority>,
    ) -> Result<super::DurablePublicOwnerPublication, SessionError> {
        if !self.scopes.is_live(target) {
            return Err(SessionError::DeadScope(target));
        }
        let snapshot = self
            .public_visibility_snapshot_in(target)
            .ok_or(SessionError::MissingDeclarationLibrary)?;
        self.validate_fresh_recovery_scope(&snapshot)?;
        self.validate_recovery_initialization(&snapshot)?;
        let lib = self.lib();
        let state = lib
            .durable_graph
            .as_ref()
            .ok_or(SessionError::WrongPublicManifestTicket)?;
        state
            .owner
            .as_ref()
            .ok_or(SessionError::WrongPublicManifestTicket)?
            .validate_owner()?;
        state
            .store
            .ensure_ready()
            .map_err(|e| SessionError::RecoveryStore(Box::new(e)))?;
        if predecessor == &successor
            || !lib.durable_public_scopes.is_empty()
            || state.graph.public_owner_state(&successor).is_some()
        {
            return Err(SessionError::WrongPublicManifestTicket);
        }
        if !lib.validate_recovered_public_owner(predecessor)? {
            return Err(SessionError::WrongPublicManifestTicket);
        }
        let surface = state
            .graph
            .surface(predecessor)
            .map_err(|e| super::recovery::graph_error(&state.path, e))?
            .ok_or(SessionError::WrongPublicManifestTicket)?;
        let previous = state
            .graph
            .public_owner_state(predecessor)
            .cloned()
            .ok_or(SessionError::WrongPublicManifestTicket)?;
        let generation = surface.declaration_root.unwrap_or(Generation(0));
        let context = lib.recovered_public_compiler_context(predecessor)?;
        let initial_facades = surface
            .initial_facades
            .clone()
            .map(|references| {
                super::lexical_projection::InitialDeclarationFacades::recover(
                    context.as_ref().map(|context| context.exact()),
                    references,
                )
            })
            .transpose()?;
        let published_sources = context
            .as_ref()
            .map(|context| context.exact().published_source_original_selections())
            .transpose()?
            .unwrap_or_default();
        if generation.0 > 0 && (context.is_none() || lib.log.recovered_at(generation).is_none()) {
            return Err(SessionError::WrongPublicManifestTicket);
        }
        let run_root = state
            .path
            .parent()
            .ok_or(SessionError::WrongPublicManifestTicket)?;
        if !authority.validate_successor(run_root, predecessor, &successor, lib.id, target)? {
            return Err(SessionError::WrongPublicManifestTicket);
        }
        let epoch = surface
            .epoch
            .checked_add(1)
            .ok_or(SessionError::WrongPublicManifestTicket)?;
        let store = state.store.clone();
        let domain = state.domain_id;
        let revision = state.store_revision;
        let graph = state
            .graph
            .prepare_owner_transfer(predecessor, successor.clone(), epoch)
            .map_err(|e| super::recovery::graph_error(&state.path, e))?;
        let mut tips = lib.tips.clone();
        tips.insert(
            target,
            super::ScopeDeclarationState {
                tip: generation,
                exact_context: context,
                published_sources,
                native_sources: Default::default(),
                inspection_world: Default::default(),
                initial_facades,
            },
        );
        let mut public_scopes = lib.durable_public_scopes.clone();
        public_scopes.insert(successor.clone(), target);
        self.public_visibility_epochs.try_reserve(1).map_err(|e| {
            SessionError::RecoveryManifest {
                path: self.lib().root.clone(),
                detail: e.to_string(),
            }
        })?;
        let admission_epoch = self.prepare_execution_admission_epoch_advance()?;
        let readiness = self.prepare_durable_public_readiness(&successor, target, admission_epoch);
        let admission_owner = self.admission_owner().clone();
        let outcome = admission_owner.with_source_owner_transfer(admission_epoch, |transition| {
            match store.commit_owner_transfer(domain, revision, &previous, successor, epoch) {
                super::StoreDisposition::Committed(receipt) => {
                    let mut graph = graph;
                    graph.install_store_state(&receipt.state);
                    let lib = self.lib_mut();
                    lib.install_committed_recovery_graph(graph, receipt.state.clone());
                    lib.tips = tips;
                    lib.durable_public_scopes = public_scopes;
                    self.public_visibility_epochs.insert(target, epoch);
                    transition.advance_epoch(admission_epoch);
                    self.recovery_initialization = None;
                    match receipt.installed_blocking() {
                        Ok(()) => super::StoreDisposition::Committed(readiness),
                        Err(error) => super::StoreDisposition::RecoveryRequired(error),
                    }
                }
                super::StoreDisposition::Refused(error) => {
                    transition.refused();
                    super::StoreDisposition::Refused(error)
                }
                super::StoreDisposition::RecoveryRequired(error) => {
                    super::StoreDisposition::RecoveryRequired(error)
                }
            }
        });
        Ok(super::durable_owner_disposition(outcome))
    }

    /// Admit bootstrap only against the exact already published actor surface.
    pub fn begin_durable_public_bootstrap(
        &mut self,
        owner: RecoveryPublicOwner,
        scope: ScopeId,
    ) -> Result<DurablePublicBootstrap, SessionError> {
        self.validate_durable_public_admission(&owner, scope)?;
        let store = self.lib().held_recovery_store()?;
        self.reserve_admitted_machine_incarnation(store.as_ref())?;
        let initial = self.validate_durable_public_admission(&owner, scope)?;
        let lib = self.lib();
        let state = lib.durable_graph.as_ref().expect("validated graph");
        let surface = state
            .graph
            .public_owner_state(&owner)
            .cloned()
            .expect("validated surface");
        let context = lib.current_exact_context_in(scope);
        Ok(DurablePublicBootstrap {
            admission_owner: self.admission_owner().clone(),
            admission_epoch: self.admission_owner().epoch(),
            session: lib.id,
            owner,
            initial,
            surface,
            context,
        })
    }

    pub(super) fn validate_durable_public_bootstrap(
        &self,
        bootstrap: &DurablePublicBootstrap,
    ) -> Result<super::PublicVisibilitySnapshot, SessionError> {
        let scope = bootstrap.initial.scope;
        let current = self
            .public_visibility_snapshot_in(scope)
            .ok_or(SessionError::DeadScope(scope))?;
        let lib = self.lib();
        if !Arc::ptr_eq(&bootstrap.admission_owner, self.admission_owner())
            || bootstrap.admission_epoch != self.admission_owner().epoch()
            || bootstrap.session != lib.id
            || current.machine_incarnation != bootstrap.initial.machine_incarnation
        {
            return Err(SessionError::WrongPublicManifestTicket);
        }
        let state = lib
            .durable_graph
            .as_ref()
            .ok_or(SessionError::WrongPublicManifestTicket)?;
        if !lib.validate_recovered_public_owner(&bootstrap.owner)?
            || lib.durable_public_scopes.get(&bootstrap.owner) != Some(&scope)
            || state.graph.public_owner_state(&bootstrap.owner) != Some(&bootstrap.surface)
        {
            return Err(SessionError::WrongPublicManifestTicket);
        }
        let surface = state
            .graph
            .surface(&bootstrap.owner)
            .map_err(|e| super::recovery::graph_error(&state.path, e))?
            .ok_or(SessionError::WrongPublicManifestTicket)?;
        let tip = (current.declaration_tip.0 > 0).then_some(current.declaration_tip);
        if surface.declaration_root != tip {
            return Err(SessionError::WrongPublicManifestTicket);
        }
        Ok(current)
    }

    /// Rebind a restored public Original only on successful bootstrap of its
    /// own durable notebook. A selected installer can have a different public
    /// root after a reload, in which case its private source remains private.
    pub(super) fn publish_recovered_source_bootstrap(
        &mut self,
        bootstrap: DurablePublicBootstrap,
        installed: super::InstalledSourcePublication,
    ) -> Result<PublicManifestCommit, SessionError> {
        let scope = self.validate_durable_public_bootstrap(&bootstrap)?.scope;
        let target = self.source_lease_in(scope)?;
        if !Arc::ptr_eq(target.original_source(), &installed.origin) {
            return Err(super::SourceAdmissionError::DifferentOriginalSource.into());
        }
        let tip = self
            .lib()
            .tips
            .get(&scope)
            .ok_or(SessionError::WrongPublicManifestTicket)?;
        let mut native_sources = tip.native_sources.clone();
        for recorded in &tip.published_sources {
            if recorded.is_recovered_birth_of(&installed.selection) {
                native_sources.retain_publication(&super::RuntimePublishedSource {
                    selection: recorded.clone(),
                    origin: Some(installed.origin.clone()),
                });
            }
        }
        target.with_open_source_admission(|| {
            let commit = self.publish_durable_public_bootstrap(bootstrap)?;
            if matches!(commit, PublicManifestCommit::Durable) {
                self.lib_mut()
                    .tips
                    .get_mut(&scope)
                    .expect("committed public bootstrap")
                    .native_sources = native_sources;
            }
            Ok(commit)
        })?
    }

    /// Publish native bootstrap's actual binding/source view under its original
    /// public owner. Declaration publication remains the declaration owner.
    pub fn publish_durable_public_bootstrap(
        &mut self,
        bootstrap: DurablePublicBootstrap,
    ) -> Result<PublicManifestCommit, SessionError> {
        let current = self.validate_durable_public_bootstrap(&bootstrap)?;
        let scope = current.scope;
        let lib = self.lib();
        let state = lib
            .durable_graph
            .as_ref()
            .ok_or(SessionError::WrongPublicManifestTicket)?;
        let surface = state
            .graph
            .surface(&bootstrap.owner)
            .map_err(|error| super::recovery::graph_error(&state.path, error))?
            .ok_or(SessionError::WrongPublicManifestTicket)?;
        let context = lib.current_exact_context_in(scope);
        let same_context = match (&context, &bootstrap.context) {
            (None, None) => true,
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            _ => false,
        };
        if current == bootstrap.initial && same_context {
            return Ok(PublicManifestCommit::Durable);
        }
        let next_epoch = current
            .epoch
            .checked_add(1)
            .ok_or(SessionError::WrongPublicManifestTicket)?;
        let scoped_context = lib.current_scoped_compiler_context_in(scope);
        let (graph, prepared_context) = super::recovery_hydration::stage_public_compiler_context(
            &state.graph,
            &state.artifact_root,
            scoped_context.as_ref(),
            surface.context_root.as_ref(),
        )?;
        let installing_context = prepared_context
            .as_ref()
            .map(|context| super::recovery::ScopedCompilerContext::new(context.exact().clone()));
        let mut replacement = (*surface).clone();
        replacement.context_root = prepared_context
            .as_ref()
            .map(|context| context.root().clone());
        replacement.epoch = next_epoch;
        replacement.initial_facades = lib
            .initial_facades_in(scope)
            .map(|selected| selected.references().to_vec());
        replacement.set_live_visibility(
            lib.id,
            &current.bindings,
            &[],
            self.recovery_source_instances(Some(&surface), &current.source_instances, &[])?,
        );
        let mut candidate = graph.candidate();
        candidate
            .replace_surface(replacement)
            .map_err(|e| super::recovery::graph_error(&state.path, e))?;
        let staged = candidate
            .prepare(state.store_revision, state.allocation_ceiling)
            .and_then(|staged| staged.with_compiler_context(prepared_context))
            .map_err(|e| super::recovery::graph_error(&state.path, e))?;
        self.public_visibility_epochs.try_reserve(1).map_err(|e| {
            SessionError::RecoveryManifest {
                path: self.lib().root.clone(),
                detail: e.to_string(),
            }
        })?;
        match super::publication_disposition(staged.commit()) {
            Ok((graph, receipt)) => {
                self.lib_mut()
                    .install_committed_recovery_graph(graph, receipt.state().clone());
                self.lib_mut()
                    .tips
                    .get_mut(&scope)
                    .expect("validated bootstrap scope")
                    .exact_context = installing_context;
                self.public_visibility_epochs.insert(scope, next_epoch);
                match receipt.installed_blocking() {
                    Ok(context) => {
                        self.lib_mut()
                            .tips
                            .get_mut(&scope)
                            .expect("installed bootstrap scope")
                            .exact_context = context;
                        Ok(PublicManifestCommit::Durable)
                    }
                    Err(error) => Ok(PublicManifestCommit::RecoveryRequired {
                        error: Box::new(SessionError::RecoveryStore(Box::new(error))),
                    }),
                }
            }
            Err(outcome) => Ok(outcome),
        }
    }

    /// Capture a binding-only publication against one exact private and public
    /// lexical view. Caller stages its bytes after releasing this checkout.
    pub fn snapshot_binding_publication(
        &self,
        owner: RecoveryPublicOwner,
        public_scope: ScopeId,
        private_scope: ScopeId,
        write_ids: Vec<SessionVarId>,
    ) -> Result<PublicManifestBase, SessionError> {
        self.snapshot_publication(owner, public_scope, private_scope, write_ids, Vec::new())
    }

    /// Shared data-plane snapshot for paired declaration publication. Every
    /// selected key must be an actual native lease owned by the private view.
    pub(super) fn snapshot_publication(
        &self,
        owner: RecoveryPublicOwner,
        public_scope: ScopeId,
        private_scope: ScopeId,
        write_ids: Vec<SessionVarId>,
        source_keys: Vec<SourceLeaseKey>,
    ) -> Result<PublicManifestBase, SessionError> {
        self.snapshot_publication_target_with_world(
            Some(owner),
            public_scope,
            private_scope,
            write_ids,
            SourceLeaseKeys::from_unsorted(source_keys),
            None,
        )
    }

    pub(super) fn capture_execution_target(
        &self,
        owner: Option<RecoveryPublicOwner>,
        intent: &Arc<super::FrozenWorldExecution>,
    ) -> Result<PublicManifestBase, SessionError> {
        let observed = self.validate_world_execution_base(intent)?;
        if intent.durable_owner() != owner.as_ref() {
            return Err(SessionError::WrongPublicManifestTicket);
        }
        self.snapshot_publication_target_with_world(
            owner,
            intent.admitted_scope(),
            intent.private_scope(),
            intent.native_write_ids().to_vec(),
            intent.private_snapshot().source_instances.clone(),
            Some(observed),
        )
    }

    fn snapshot_publication_target_with_world(
        &self,
        owner: Option<RecoveryPublicOwner>,
        public_scope: ScopeId,
        private_scope: ScopeId,
        write_ids: Vec<SessionVarId>,
        source_keys: SourceLeaseKeys,
        world: Option<CurrentWorldExecution<'_>>,
    ) -> Result<PublicManifestBase, SessionError> {
        use tidepool_codegen::binding_table::BindingPromotionError;

        if !self.scopes.is_live(public_scope) {
            return Err(SessionError::DeadScope(public_scope));
        }
        if !self.scopes.is_live(private_scope) {
            return Err(SessionError::DeadScope(private_scope));
        }
        self.bindings
            .validate_exact_publication_in(
                &self.scopes,
                private_scope,
                public_scope,
                &write_ids,
                &source_keys,
            )
            .map_err(SessionError::InvalidPublicBindingPromotion)?;
        let expected_public = self
            .public_visibility_snapshot_in(public_scope)
            .ok_or(SessionError::MissingDeclarationLibrary)?;
        let lib = self
            .lib
            .as_ref()
            .ok_or(SessionError::MissingDeclarationLibrary)?;
        let (public_view, intent) = if let Some(CurrentWorldExecution(execution)) = world {
            if execution.private_scope() != private_scope
                || execution.admitted_scope() != public_scope
            {
                return Err(SessionError::WrongPublicManifestTicket);
            }
            let public = lib
                .tips
                .get(&public_scope)
                .and_then(|tip| tip.inspection_world.live())
                .ok_or(SessionError::WorldCellPublicationBaseStale)?;
            let public_custody = public.base.observed_leases()?;
            if !self.retained_world_base_is_current(
                &public.base,
                &public.base.source,
                &public_custody.original_source,
            )? {
                return Err(SessionError::WorldCellPublicationBaseStale);
            }
            (
                super::PublicationViewWitness::World {
                    key: public.base.key.clone(),
                    binding_snapshot: public.base.binding_snapshot.clone(),
                    logical: *public.world.logical_id(),
                },
                super::PublicationIntent::Final(execution.clone()),
            )
        } else {
            (
                super::PublicationViewWitness::Finite(
                    self.compile_view_digest_in(public_scope)
                        .ok_or(SessionError::StaleStagedDeclaration)?,
                ),
                super::PublicationIntent::HostBindings {
                    snapshot: self
                        .public_visibility_snapshot_in(private_scope)
                        .ok_or(SessionError::MissingDeclarationLibrary)?,
                    view: super::PublicationViewWitness::Finite(
                        self.compile_view_digest_in(private_scope)
                            .ok_or(SessionError::StaleStagedDeclaration)?,
                    ),
                },
            )
        };
        let semantic = super::PublicationSemanticBase {
            library: lib.compile_view_identity,
            expected_public,
            public_view,
            intent,
        };
        let base = if let Some(owner) = owner {
            let previous = lib
                .durable_graph
                .as_ref()
                .and_then(|state| state.graph.resident_surface(&owner));
            let final_source_instances = self.recovery_source_instances(
                previous.as_deref(),
                &semantic.expected_public.source_instances,
                &source_keys,
            )?;
            let mut binding_writes = Vec::with_capacity(write_ids.len());
            for &id in &write_ids {
                let entry =
                    self.bindings
                        .get(id)
                        .ok_or(SessionError::InvalidPublicBindingPromotion(
                            BindingPromotionError::MissingOrForeignBinding,
                        ))?;
                binding_writes.push((entry.name.0.clone(), id));
            }
            lib.snapshot_public_manifest(
                owner,
                super::OwnerStamp::capture(self.admission_owner()),
                semantic,
                public_scope,
                private_scope,
                write_ids,
                source_keys,
                binding_writes,
                final_source_instances,
            )?
        } else {
            if lib
                .durable_public_scopes
                .values()
                .any(|scope| *scope == public_scope)
            {
                return Err(SessionError::WrongPublicManifestTicket);
            }
            PublicManifestBase {
                owner_stamp: super::OwnerStamp::capture(self.admission_owner()),
                semantic,
                session: lib.id,
                path: lib.root.clone(),
                target: super::PublicPublicationBaseline::Ephemeral,
                public_scope,
                private_scope,
                write_ids,
                source_keys,
            }
        };
        Ok(base)
    }

    /// Exact semantic and durable preflight happens before the short commit claim.
    pub fn attempt_public_manifest(
        &mut self,
        ticket: StagedPublicManifest,
        decision: &Arc<PublicationDecision>,
    ) -> Result<super::PublicationAttempt, SessionError> {
        self.attempt_public_manifest_admitted(ticket, || decision.claim_commit())
    }
    /// Reacquire a coherent write base, retaining compiler authority and identity.
    /// Interference since the failed attempt can still require semantic rebasing.
    pub fn restage_publication_metadata(
        &mut self,
        mut certified: super::CertifiedPublication,
    ) -> Result<super::PublicationAttempt, SessionError> {
        let old = certified.base();
        if !old.owner_stamp.matches(self.admission_owner())
            || !self.scopes.is_live(old.public_scope)
            || !self.scopes.is_live(old.private_scope)
            || self
                .lib
                .as_ref()
                .is_none_or(|lib| lib.compile_view_identity != old.semantic.library)
        {
            return Ok(super::PublicationAttempt::Settled(
                PublicManifestCommit::Refused {
                    error: Box::new(SessionError::StaleStagedDeclaration),
                },
            ));
        }
        let owner = match &old.target {
            super::PublicPublicationBaseline::Durable(base) => Some(base.owner.clone()),
            super::PublicPublicationBaseline::Ephemeral => None,
        };
        let observed = match &old.semantic.intent {
            super::PublicationIntent::Final(intent) => {
                match self.validate_world_execution_base(intent) {
                    Ok(observed) => Some(observed),
                    Err(error) => {
                        return Ok(super::PublicationAttempt::Settled(
                            PublicManifestCommit::Refused {
                                error: Box::new(error),
                            },
                        ))
                    }
                }
            }
            super::PublicationIntent::HostBindings { .. } => None,
        };
        let current = self.snapshot_publication_target_with_world(
            owner,
            old.public_scope,
            old.private_scope,
            old.write_ids.clone(),
            old.source_keys.clone(),
            observed,
        )?;
        match &old.semantic.intent {
            super::PublicationIntent::HostBindings { snapshot, view }
                if current.semantic.expected_private() != snapshot
                    || current.semantic.private_view() != view =>
            {
                return Ok(super::PublicationAttempt::Settled(
                    PublicManifestCommit::Refused {
                        error: Box::new(SessionError::StaleStagedDeclaration),
                    },
                ));
            }
            super::PublicationIntent::Final(intent)
                if current.semantic.expected_public != old.semantic.expected_public
                    || current.semantic.public_view != old.semantic.public_view =>
            {
                return Ok(super::PublicationAttempt::Rebase(intent.clone()));
            }
            _ => {}
        }
        *certified.base_mut() = current;
        Ok(super::PublicationAttempt::RestageMetadata(certified))
    }

    /// Revalidate the original compiler association, physical custody and
    /// current private winners before using the frozen execution's facts.
    fn validate_world_execution_base<'a>(
        &'a self,
        intent: &'a Arc<super::FrozenWorldExecution>,
    ) -> Result<CurrentWorldExecution<'a>, SessionError> {
        let world = intent.world();
        if !intent.owner_matches(self.admission_owner()) {
            return Err(super::SessionTransitionReason::OwnerChanged.into());
        }
        if !self.scopes.is_live(intent.admitted_scope())
            || !self.scopes.is_live(intent.private_scope())
        {
            return Err(super::SessionTransitionReason::ScopeRevoked.into());
        }
        let lib = self
            .lib
            .as_ref()
            .ok_or(SessionError::MissingDeclarationLibrary)?;
        if lib.compile_view_identity != intent.library() {
            return Err(super::SessionTransitionReason::OwnerChanged.into());
        }
        if self
            .public_visibility_snapshot_in(intent.private_scope())
            .as_ref()
            != Some(intent.private_snapshot())
            || !intent.private_view_is_current(self)?
        {
            return Err(super::SessionTransitionReason::PreparedValueChanged.into());
        }
        let live = lib
            .tips
            .get(&intent.private_scope())
            .and_then(|state| state.inspection_world.live());
        if !live.is_some_and(|association| Arc::ptr_eq(association, &world.private))
            || !self.retained_world_base_is_current(
                &world.private.base,
                &world.source,
                &world.original_source,
            )?
        {
            return Err(super::SessionTransitionReason::PreparedValueChanged.into());
        }
        Ok(CurrentWorldExecution(intent))
    }

    /// Admit the frontend's short control claim only after exact native preflight.
    /// The claim callback must not await or perform native publication itself.
    pub fn attempt_public_manifest_admitted(
        &mut self,
        staged: StagedPublicManifest,
        claim: impl FnOnce() -> Option<super::PublicationClaim>,
    ) -> Result<super::PublicationAttempt, SessionError> {
        let ticket = staged.base();
        if let super::PublicationIntent::Final(intent) = &ticket.semantic.intent {
            let world = intent.world();
            {
                let mut originals = vec![world.original_source.clone()];
                let mut targets = vec![
                    world.target.clone(),
                    intent.retained_private_scope().clone(),
                ];
                if let Some(public) = self
                    .lib
                    .as_ref()
                    .and_then(|lib| lib.tips.get(&ticket.public_scope))
                    .and_then(|tip| tip.inspection_world.live())
                {
                    let current = public.base.observed_leases()?;
                    originals.push(current.original_source);
                    targets.push(current.target);
                }
                return super::RuntimeOriginalSource::with_sources_and_targets(
                    originals,
                    targets,
                    |sources, _| {
                        super::RuntimeSourceAdmission::with_open_admissions(
                            sources.iter().map(|source| source.source_admission()),
                            || self.attempt_public_manifest_open(staged, claim),
                        )
                    },
                )?;
            }
        }
        self.attempt_public_manifest_open(staged, claim)
    }

    fn attempt_public_manifest_open(
        &mut self,
        staged: StagedPublicManifest,
        claim: impl FnOnce() -> Option<super::PublicationClaim>,
    ) -> Result<super::PublicationAttempt, SessionError> {
        let ticket = staged.base();
        if !ticket.owner_stamp.matches(self.admission_owner())
            || !self.scopes.is_live(ticket.public_scope)
            || !self.scopes.is_live(ticket.private_scope)
            || self
                .lib
                .as_ref()
                .is_none_or(|lib| lib.compile_view_identity != ticket.semantic.library)
        {
            return Ok(super::PublicationAttempt::Settled(
                PublicManifestCommit::Refused {
                    error: Box::new(SessionError::StaleStagedDeclaration),
                },
            ));
        }
        let lib = self
            .lib
            .as_ref()
            .ok_or(SessionError::MissingDeclarationLibrary)?;
        let world_execution = match &ticket.semantic.intent {
            super::PublicationIntent::Final(intent) => {
                if let Err(error) = self.validate_world_execution_base(intent) {
                    return Ok(super::PublicationAttempt::Settled(
                        PublicManifestCommit::Refused {
                            error: Box::new(error),
                        },
                    ));
                }
                Some(intent.clone())
            }
            super::PublicationIntent::HostBindings { snapshot, view } => {
                if self
                    .public_visibility_snapshot_in(ticket.private_scope)
                    .as_ref()
                    != Some(snapshot)
                    || !view.is_current(self, ticket.private_scope)?
                {
                    return Ok(super::PublicationAttempt::Settled(
                        PublicManifestCommit::Refused {
                            error: Box::new(SessionError::StaleStagedDeclaration),
                        },
                    ));
                }
                None
            }
        };
        let activation_input = world_execution.as_ref().is_some_and(|intent| {
            intent.binding_policy == super::BindingPublicationPolicy::ActivationInput
        });
        if activation_input
            && lib
                .current_decl_heads_in(ticket.public_scope)
                .iter()
                .any(|(name, _)| name == "sessionInput")
        {
            return Ok(super::PublicationAttempt::Settled(
                PublicManifestCommit::Refused {
                    error: Box::new(SessionError::StaleStagedDeclaration),
                },
            ));
        }
        if self
            .public_visibility_snapshot_in(ticket.public_scope)
            .as_ref()
            != Some(&ticket.semantic.expected_public)
            || !ticket
                .semantic
                .public_view
                .is_current(self, ticket.public_scope)?
        {
            return Ok(match &ticket.semantic.intent {
                super::PublicationIntent::Final(intent) => {
                    super::PublicationAttempt::Rebase(intent.clone())
                }
                super::PublicationIntent::HostBindings { .. } => {
                    super::PublicationAttempt::RestageMetadata(staged.into_certified())
                }
            });
        }
        let (ticket, ready, publication) = match staged.0 {
            super::StagedPublication::Bindings { base, target } => {
                let Some(ready) = lib.prepare_public_manifest_target(
                    &base,
                    target,
                    |surface, captured, live| Ok(surface.on_current(&captured.owner, &live.graph)),
                )?
                else {
                    return Ok(super::PublicationAttempt::RestageMetadata(
                        super::CertifiedPublication::Bindings(base),
                    ));
                };
                (base, ready, None)
            }
            super::StagedPublication::Declarations {
                accepted,
                target,
                declaration,
            } => {
                let base = &accepted.base.public;
                if !lib.declaration_publication_is_ready(base, &declaration) {
                    return Ok(super::PublicationAttempt::Settled(
                        PublicManifestCommit::Refused {
                            error: Box::new(SessionError::StaleStagedDeclaration),
                        },
                    ));
                }
                let Some(ready) = lib.prepare_public_manifest_target(
                    base,
                    target,
                    |declaration, captured, live| {
                        if declaration.expected_revision() != captured.store_revision {
                            return Err(SessionError::WrongPublicManifestTicket);
                        }
                        Ok((captured.store_revision == live.store_revision).then_some(declaration))
                    },
                )?
                else {
                    return Ok(super::PublicationAttempt::RestageMetadata(
                        super::CertifiedPublication::Declarations(accepted),
                    ));
                };
                (accepted.base.public, ready, Some(declaration))
            }
        };
        let next_epoch = self.prepare_public_visibility_advance(ticket.public_scope)?;
        let prepared = if let Some(declaration) = &publication {
            self.bindings.prepare_authored_source_publication_in(
                &self.scopes,
                ticket.private_scope,
                ticket.public_scope,
                &ticket.write_ids,
                &ticket.source_keys,
                &declaration.source_domain_owners,
            )
        } else {
            self.bindings.prepare_exact_publication_in(
                &self.scopes,
                ticket.private_scope,
                ticket.public_scope,
                &ticket.write_ids,
                &ticket.source_keys,
            )
        }
        .map_err(SessionError::InvalidPublicBindingPromotion)?;
        let prepared = match &ticket.semantic.intent {
            super::PublicationIntent::Final(intent) => self
                .bindings
                .prepare_world_execution_selection(
                    &self.scopes,
                    ticket.private_scope,
                    ticket.public_scope,
                    &intent.world().selection,
                    prepared,
                )
                .map_err(SessionError::InvalidPublicBindingPromotion)?,
            super::PublicationIntent::HostBindings { .. } => prepared,
        };
        let declared_names = publication
            .as_ref()
            .map_or(&[][..], |declaration| declaration.declared_names.as_slice());
        let prepared = self
            .bindings
            .prepare_binding_publication_removals(prepared, declared_names)
            .map_err(SessionError::InvalidPublicBindingPromotion)?;
        // One projection witnesses both runtime binding retirement and the
        // compiler World's visible-name delta. It is taken after removals and
        // from the exact prepared promotion that can commit.
        let projection = self
            .bindings
            .prepared_promotion_projection(self.scope_tree(), &prepared)
            .map_err(SessionError::InvalidPublicBindingPromotion)?;
        for entry in projection.retained_bindings() {
            let entry = entry.map_err(SessionError::InvalidPublicBindingPromotion)?;
            let handle = entry.value.handle;
            if self
                .prepared()
                .and_then(|engine| engine.prepared_handle_of(handle.raw()))
                != Some(handle)
            {
                return Err(SessionError::InvalidPublicBindingPromotion(
                    tidepool_codegen::binding_table::BindingPromotionError::MissingOrForeignBinding,
                ));
            }
        }
        if projection.target_scope() != ticket.public_scope {
            return Err(SessionError::WorldCellPublicationBaseStale);
        }
        let promoted_world = if let Some(intent) = &world_execution {
            let world = intent.world();
            let public = self
                .lib()
                .tips
                .get(&ticket.public_scope)
                .and_then(|tip| tip.inspection_world.live())
                .ok_or(SessionError::WorldCellPublicationBaseStale)?;
            let public_custody = public.base.observed_leases()?;
            if !self.retained_world_base_is_current(
                &public.base,
                &public.base.source,
                &public_custody.original_source,
            )? || !public.base.target.matches(&world.target)
            {
                return Err(SessionError::WorldCellPublicationBaseStale);
            }
            let declaration = publication
                .as_ref()
                .map(|declaration| {
                    let mut imports = self.lib().workbench_imports_in(ticket.public_scope);
                    imports.extend(&declaration.joined.turn.workbench_imports);
                    public
                        .world
                        .prepare_declaration_publication(
                            declaration.joined.evidence.composition(),
                            imports.source_lines(),
                        )
                        .map_err(SessionError::from)
                })
                .transpose()?;
            use tidepool_toolchain::compiler_world::CompletedPrivateCompilerProgress;
            let successor = match &world.progress {
                CompletedPrivateCompilerProgress::Unchanged
                | CompletedPrivateCompilerProgress::HostChanged(_)
                    if declaration.is_some() =>
                {
                    return Err(SessionError::WorldCellPublicationIncomplete);
                }
                CompletedPrivateCompilerProgress::Unchanged => public.world.clone(),
                CompletedPrivateCompilerProgress::Checked(_)
                | CompletedPrivateCompilerProgress::TerminalPrefix(_)
                | CompletedPrivateCompilerProgress::HostChanged(_) => {
                    public.world.promote_private_bindings(
                        &world.association.world,
                        &world.private.world,
                        ticket.public_scope.0,
                        &world.progress,
                        declaration,
                        projection.visible_changes().map(|(name, entry)| {
                            (
                                name.0.as_str(),
                                entry.map(|entry| (entry.id, entry.scope.0)),
                            )
                        }),
                    )?
                }
            };
            let (bindings, binding_snapshot) = projection
                .into_scope_facts()
                .map_err(SessionError::InvalidPublicBindingPromotion)?;
            Some(Arc::new(super::inspection::InspectionWorldAssociation {
                base: super::inspection::InspectionWorldBase {
                    scope: ticket.public_scope,
                    binding_snapshot: Arc::new(binding_snapshot),
                    key: self
                        .compile_view_key(
                            publication.as_ref().map_or_else(
                                || self.lib().scope_tip(ticket.public_scope),
                                |declaration| declaration.generation,
                            ),
                            bindings,
                            next_epoch,
                        )
                        .ok_or(SessionError::DeadScope(ticket.public_scope))?,
                    owner: self.admission_owner().clone(),
                    epoch: self.admission_owner().epoch(),
                    source: world.source.clone(),
                    original_source: super::inspection::InspectionWorldSourceObservation::new(
                        &world.original_source,
                    ),
                    target: super::inspection::InspectionWorldLeaseObservation::new(&world.target),
                },
                world: successor,
            }))
        } else {
            None
        };
        self.public_visibility_epochs
            .try_reserve(1)
            .map_err(|error| SessionError::RecoveryManifest {
                path: self.lib().root.clone(),
                detail: error.to_string(),
            })?;
        let public_scope = ticket.public_scope;
        let declaration = publication
            .map(|declaration| {
                self.lib_mut()
                    .prepare_resident_declaration(public_scope, declaration)
            })
            .transpose()?;
        // The source guards and exclusive checkout still cover this final
        // compare after every fallible construction, before the commit claim.
        if let Some(intent) = &world_execution {
            let current = self.validate_world_execution_base(intent).and_then(|_| {
                if ticket
                    .semantic
                    .public_view
                    .is_current(self, ticket.public_scope)?
                {
                    Ok(())
                } else {
                    Err(super::SessionTransitionReason::PublicBaselineChanged.into())
                }
            });
            if let Err(error) = current {
                return Ok(super::PublicationAttempt::Settled(
                    PublicManifestCommit::Refused {
                        error: Box::new(error),
                    },
                ));
            }
        }
        let reservation = self
            .bindings
            .reserve_promotion(&self.scopes, prepared)
            .map_err(SessionError::InvalidPublicBindingPromotion)?;
        let Some(claim) = claim() else {
            return Ok(super::PublicationAttempt::Settled(
                PublicManifestCommit::Cancelled,
            ));
        };
        let Self {
            lib,
            machine,
            public_visibility_epochs,
            ..
        } = self;
        let world_promotion = promoted_world.as_ref().map(|published| {
            (
                *world_execution
                    .as_ref()
                    .expect("World promotion has its original execution")
                    .world()
                    .private
                    .world
                    .logical_id(),
                *lib.as_ref()
                    .expect("preflight library")
                    .tips
                    .get(&public_scope)
                    .and_then(|tip| tip.inspection_world.live())
                    .expect("prepared public World")
                    .world
                    .logical_id(),
                *published.world.logical_id(),
            )
        });
        let outcome = lib
            .as_mut()
            .expect("preflight library")
            .publish_staged_public_manifest_unchecked(public_scope, ready, declaration, |lib| {
                let bindings = reservation.commit();
                Self::settle_native_domain_retirements(bindings, machine.as_mut());
                public_visibility_epochs.insert(public_scope, next_epoch);
                if let Some(world) = promoted_world {
                    lib.tips
                        .get_mut(&public_scope)
                        .expect("the prepared public World association exists")
                        .inspection_world
                        .install(world);
                }
            });
        match &outcome {
            PublicManifestCommit::Durable | PublicManifestCommit::Ephemeral => {
                claim.published();
                if let Some((private_world, predecessor_world, published_world)) = world_promotion {
                    tracing::debug!(target: "exomonad_harness::timing",
                        private_world = ?private_world,
                        predecessor_world = ?predecessor_world,
                        published_world = ?published_world,
                        "checked World public promotion installed");
                }
            }
            PublicManifestCommit::Refused { .. } => {
                claim.before_rename_failure();
            }
            PublicManifestCommit::RecoveryRequired { .. } => {
                // Visibility is unknown. Keep the cancellation/claim fence
                // unresolved until the storage owner can be recovered.
                drop(claim);
            }
            PublicManifestCommit::Cancelled => {
                unreachable!("prepared publication")
            }
        }
        Ok(super::PublicationAttempt::Settled(outcome))
    }

    pub(super) fn publication_views_are_current(
        &self,
        public: &super::PublicVisibilitySnapshot,
        private: &super::PublicVisibilitySnapshot,
    ) -> bool {
        self.public_visibility_snapshot_in(public.scope).as_ref() == Some(public)
            && self.public_visibility_snapshot_in(private.scope).as_ref() == Some(private)
    }

    /// Record a materialized value binding in `scope`'s frame.
    /// `bind(e) == bind_in(ScopeId::ROOT, e)`.
    ///
    /// Rejects a dead `scope` (never minted, or already retired) BEFORE
    /// touching the binding table: a binding written under a dead scope
    /// would sit in a frame no lookup chain ever walks and
    /// [`Self::retire_scope`] can never drain — for a mounted persistent
    /// root, a permanent GC root by construction. Every caller must check
    /// liveness before consuming whatever ownership transfer led here (a
    /// [`super::resident::RootCustody`] or an adopted
    /// [`ValueHandle`](tidepool_codegen::suspension::ValueHandle)) — this
    /// check is the backstop, not the first line, since `bind_in` failing here
    /// is too late to return an adopted root to the machine's registry.
    pub fn bind_in(&mut self, scope: ScopeId, entry: BindingEntry) -> Result<(), SessionError> {
        self.admit_source_work_in(scope)?;

        if !self.scopes.is_live(scope) {
            return Err(SessionError::DeadScope(scope));
        }
        self.bindings.validate_bind_in(scope, &entry)?;
        let is_new = self.bindings.get(entry.id).is_none();
        let record = BindRecord::of(&entry);
        self.bindings.bind_in(scope, entry)?;
        if is_new {
            self.binding_index.on_bind_record(&record);
        }
        Ok(())
    }

    pub(super) fn bind_in_with_scope_snapshot(
        &mut self,
        scope: ScopeId,
        entry: BindingEntry,
        stamp: &super::OwnerStamp,
    ) -> Result<PrivateHostBindingCommit, SessionError> {
        if !stamp.matches(self.admission_owner())
            || self.bindings.get(entry.id).is_some()
            || self.is_stub_module(entry.module)
        {
            return Err(SessionError::StaleStagedDeclaration);
        }
        self.ensure_public_visibility_capacity(scope, 2)?;
        self.admit_source_work_in(scope)?;
        if !self.scopes.is_live(scope) {
            return Err(SessionError::DeadScope(scope));
        }
        let next_epoch = self.prepare_public_visibility_advance(scope)?;
        let rollback_epoch = self.checked_public_visibility_after(scope, 2)?;
        let binding = entry.id;
        let is_new = self.bindings.get(entry.id).is_none();
        let record = BindRecord::of(&entry);
        let (_, snapshot) = self
            .bindings
            .bind_in_with_scope_snapshot(&self.scopes, scope, entry)
            .map_err(|error| match error {
                tidepool_codegen::binding_table::BindingScopeMutationError::Identity(error) => {
                    SessionError::InvalidBindingIdentity(error)
                }
                tidepool_codegen::binding_table::BindingScopeMutationError::Selection(error) => {
                    SessionError::InvalidPublicBindingPromotion(error)
                }
            })?;
        if is_new {
            self.binding_index.on_bind_record(&record);
        }
        self.commit_public_visibility_advance(scope, next_epoch);
        Ok(PrivateHostBindingCommit {
            snapshot,
            rollback: PrivateHostBindingRollback {
                stamp: stamp.clone(),
                scope,
                binding,
                epoch: rollback_epoch,
            },
        })
    }

    /// Atomically move `entry.name` from this scope's persistent declaration environment to its
    /// materialized value store. Durable retraction is the commit point: if
    /// it fails, the binding table is untouched and the caller must report the
    /// failure rather than a successful bind.
    pub fn bind_replacing_decl_in(
        &mut self,
        scope: ScopeId,
        entry: BindingEntry,
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
    ) -> Result<ValuePlaneCommit, SessionError> {
        let receipt = self.bind_replacing_decls_in(scope, vec![entry], settlement)?;
        #[allow(clippy::expect_used, reason = "one entry yields one receipt")]
        Ok(receipt
            .bindings
            .into_iter()
            .next()
            .expect("one materialization receipt"))
    }

    /// Publish a compiler-typed alias of an already registered binding root.
    /// The handle belongs to the source binding, so a failed declaration retract
    /// must never pass it through the new-root cleanup path used by a bind.
    pub(crate) fn publish_alias_in(
        &mut self,
        scope: ScopeId,
        entry: BindingEntry,
        source: SessionVarId,
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
    ) -> Result<ValuePlaneCommit, SessionError> {
        if !self.scopes.is_live(scope) {
            return Err(SessionError::DeadScope(scope));
        }
        let provenance = self.binding_provenance.get(&source.raw()).cloned();
        let alias_id = entry.id;
        let name = entry.name.0.clone();
        self.bindings.validate_bind_in(scope, &entry)?;
        self.retract_value_heads_in(scope, std::slice::from_ref(&name), settlement)?;
        let receipt = ValuePlaneCommit {
            name,
            module: entry.module,
        };
        // Built from `entry` BEFORE the fallible `bind_alias_in` call
        // consumes it, but only indexed after that call actually succeeds
        // (below) -- an alias whose bind never happened must never appear
        // in the index either.
        let record = BindRecord::of(&entry);
        #[allow(
            clippy::expect_used,
            reason = "source liveness and identity are checked by the sole caller, publish_captured_alias_in, and retract_many_in above touches only the decl plane, never source's value-plane entry"
        )]
        let (_, expired) = self
            .bindings
            .bind_alias_in(scope, entry, source)
            .expect("source and alias identity validated before declaration retraction");
        self.binding_index.on_bind_record(&record);
        if let Some(provenance) = provenance {
            self.record_binding_provenance(alias_id.raw(), provenance);
        }
        self.release_binding_roots(expired);
        Ok(receipt)
    }

    /// Root-scope [`Self::bind_replacing_decl_in`].
    pub fn bind_replacing_decl(
        &mut self,
        entry: BindingEntry,
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
    ) -> Result<ValuePlaneCommit, SessionError> {
        self.bind_replacing_decl_in(ScopeId::ROOT, entry, settlement)
    }

    /// Atomically materialize a whole binding set. The declaration-environment
    /// retraction is one durable generation for every affected name; only after
    /// it succeeds are entries installed in the value table.  On any failure,
    /// every produced root is retired before the error returns, so none becomes
    /// an unowned persistent GC root.
    #[allow(
        clippy::expect_used,
        reason = "the complete set is preflighted under the exclusive session checkout"
    )]
    pub fn bind_replacing_decls_in(
        &mut self,
        scope: ScopeId,
        entries: Vec<BindingEntry>,
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
    ) -> Result<MaterializationSetCommit, SessionError> {
        match self.admit_source_work_in(scope) {
            Ok(()) => (),
            Err(error) => {
                self.discard_unbound_entries(entries);
                return Err(error.into());
            }
        };

        if let Err(error) = self.validate_binding_set_in(scope, &entries) {
            self.discard_unbound_entries(entries);
            return Err(error);
        }
        let names: Vec<String> = entries
            .iter()
            .filter(|entry| self.bindings.get(entry.id).is_none())
            .map(|entry| entry.name.0.clone())
            .collect();
        if let Err(error) = self.retract_value_heads_in(scope, &names, settlement) {
            self.discard_unbound_entries(entries);
            return Err(error);
        }
        let bindings = entries
            .into_iter()
            .map(|entry| {
                let receipt = ValuePlaneCommit {
                    name: entry.name.0.clone(),
                    module: entry.module,
                };
                self.bind_in(scope, entry)
                    .expect("complete binding set preflighted before declaration retraction");
                receipt
            })
            .collect();
        Ok(MaterializationSetCommit { bindings })
    }

    /// Prepare the sealed item's complete private overlay before publication.
    pub(super) fn prepare_checked_private_values_in(
        &mut self,
        ticket: &super::admission::CheckedCaptureTicket,
        entries: Vec<BindingEntry>,
        stage: super::resident::CheckedCaptureStage,
        provenance: Arc<super::resident::ProgramProvenance>,
    ) -> Result<PreparedCheckedBindings, SessionError> {
        let scope = ticket.scope();
        self.admit_source_work_in(scope)?;
        stage.validate(self, ticket)?;
        let expected = ticket
            .execution()
            .bound_binder_identities()
            .collect::<Vec<_>>();
        let handles_match = self.prepared().is_some_and(|engine| {
            entries.iter().all(|entry| {
                engine.prepared_handle_of(entry.value.handle.raw()) == Some(entry.value.handle)
            })
        });
        let generation = Generation(ticket.execution().value_generation()?);
        if !self.scopes.is_live(scope)
            || !handles_match
            || entries.len() != expected.len()
            || entries.iter().zip(expected).any(|(entry, (name, id))| {
                entry.name.0 != name
                    || entry.id.raw() != id
                    || entry.scope != scope
                    || entry.module != SessionModule::val(generation)
                    || entry.value.identity.unit != "main"
                    || entry.value.identity.module != entry.module.module_name()
                    || entry.value.identity.occurrence != name
                    || entry.value.identity.namespace != "value"
                    || entry.value.identity.record_parent.is_some()
            })
        {
            return Err(SessionError::StaleStagedDeclaration);
        }
        let mut ids = std::collections::HashSet::new();
        for entry in &entries {
            if !ids.insert(entry.id) || self.bindings.get(entry.id).is_some() {
                return Err(
                    tidepool_codegen::binding_table::BindingIdentityError { id: entry.id }.into(),
                );
            }
            self.bindings.validate_bind_in(scope, entry)?;
        }
        self.bindings
            .validate_capture_capacity(entries.len())
            .map_err(SessionError::InvalidPublicBindingPromotion)?;
        if self.compiler_input_revision == 0 {
            return Err(SessionError::CompilerInputWitnessExhausted {
                revision: self.compiler_input_revision,
                possible_retirements: 0,
            });
        }
        let epoch = self.prepare_public_visibility_advance(scope)?;
        Ok(PreparedCheckedBindings {
            scope,
            entries,
            stage,
            epoch,
            provenance,
        })
    }

    /// The complete set was checked under exclusive checkout. Source admission
    /// is held by the capture commit, so insertion must not reacquire that gate.
    pub(super) fn commit_checked_private_values_in(&mut self, prepared: PreparedCheckedBindings) {
        let PreparedCheckedBindings {
            scope,
            entries,
            stage,
            epoch,
            provenance,
        } = prepared;
        for entry in entries {
            let record = BindRecord::of(&entry);
            let id = entry.id.raw();
            self.bindings
                .bind_in(scope, entry)
                .expect("prepared checked binding identity");
            self.binding_index.on_bind_record(&record);
            self.record_binding_provenance(id, Arc::clone(&provenance));
        }
        stage.commit(self);
        self.commit_public_visibility_advance(scope, epoch);
    }

    fn validate_binding_set_in(
        &self,
        scope: ScopeId,
        entries: &[BindingEntry],
    ) -> Result<(), SessionError> {
        if !self.scopes.is_live(scope) {
            return Err(SessionError::DeadScope(scope));
        }
        let mut ids = std::collections::HashSet::new();
        for entry in entries {
            if !ids.insert(entry.id) {
                return Err(
                    tidepool_codegen::binding_table::BindingIdentityError { id: entry.id }.into(),
                );
            }
            self.bindings.validate_bind_in(scope, entry)?;
        }
        Ok(())
    }

    pub(crate) fn validate_new_binding_ids(
        &self,
        ids: impl IntoIterator<Item = SessionVarId>,
    ) -> Result<(), SessionError> {
        let mut unique = std::collections::HashSet::new();
        for id in ids {
            if !unique.insert(id) || self.bindings.get(id).is_some() {
                return Err(tidepool_codegen::binding_table::BindingIdentityError { id }.into());
            }
        }
        Ok(())
    }

    /// Root-scope [`Self::bind_replacing_decls_in`].
    pub fn bind_replacing_decls(
        &mut self,
        entries: Vec<BindingEntry>,
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
    ) -> Result<MaterializationSetCommit, SessionError> {
        self.bind_replacing_decls_in(ScopeId::ROOT, entries, settlement)
    }

    /// Dispose roots that were produced by a completed materialization but
    /// could not enter the persistent binding store. Dropping their copied
    /// handle identities does not release the machine's retained values.
    fn discard_unbound_entries(&mut self, entries: Vec<BindingEntry>) {
        let owned = self
            .bindings
            .iter_live()
            .map(|entry| entry.value.handle.raw().0)
            .collect::<std::collections::HashSet<_>>();
        let mut released = std::collections::HashSet::new();
        if let Some(engine) = self.machine.as_mut() {
            // A prepared entry's root is its adopted handle.
            for entry in entries {
                let BoundValue { handle, .. } = entry.value;
                if !owned.contains(&handle.raw().0) && released.insert(handle.raw().0) {
                    engine.release(handle);
                }
            }
        }
    }

    /// Commit declarations, then remove any same-scope materialized names they
    /// replace.  Definition is fallible and happens first, so a failed module
    /// write/validation leaves the old value view intact.  Once it succeeds,
    /// frame removal is in-memory and infallible; the receipt is the single
    /// committed source of truth for frontend metadata updates.
    pub fn define_replacing_values_in(
        &mut self,
        scope: ScopeId,
        decl_texts: &[&str],
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
    ) -> Result<DeclarationPlaneCommit, SessionError> {
        self.commit_declarations_in(scope, decl_texts, &SourceImports::new(), settlement)
    }

    /// Own declaration validation, capture retention, and value-name replacement
    /// as one commit. Neither frontend entry point can omit a lifetime step.
    fn commit_declarations_in(
        &mut self,
        scope: ScopeId,
        decl_texts: &[&str],
        external: &SourceImports,
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
    ) -> Result<DeclarationPlaneCommit, SessionError> {
        self.admit_source_work_in(scope)?;

        if !self.scopes.is_live(scope) {
            return Err(SessionError::DeadScope(scope));
        }
        #[allow(clippy::expect_used, reason = "decl plane present")]
        let lib = self.lib.as_ref().expect("decl plane present");
        let Some(receipt) = lib.declaration_receipt(decl_texts, settlement)? else {
            let generation = lib.scope_tip(scope);
            return Ok(DeclarationPlaneCommit {
                generation,
                module: SessionModule::lib(generation),
                items: Vec::new(),
                evicted_values: Vec::new(),
            });
        };
        self.commit_declaration_receipt_in(scope, &receipt, external, settlement)
    }

    /// Consume compiler-owned source facts through the same capture and
    /// value-replacement boundary as ordinary definitions.
    pub fn commit_declaration_receipt_in(
        &mut self,
        scope: ScopeId,
        receipt: &super::DeclarationReceipt,
        external: &SourceImports,
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
    ) -> Result<DeclarationPlaneCommit, SessionError> {
        self.admit_source_work_in(scope)?;
        if !self.scopes.is_live(scope) {
            return Err(SessionError::DeadScope(scope));
        }
        if self.lib().durable_graph.is_some() {
            let staged = self.stage_declarations_in(scope, receipt, external, &[], settlement)?;
            return self.adopt_staged_declaration_in(staged);
        }
        let next_epoch = self.prepare_public_visibility_advance(scope)?;
        let mut persistent_imports = external.clone();
        persistent_imports.extend(&self.workbench_imports_in(scope));
        let mut replaced_names: Vec<String> = receipt
            .items
            .iter()
            .flat_map(super::ExportItem::value_names)
            .map(str::to_owned)
            .collect();
        replaced_names.sort();
        replaced_names.dedup();
        // Built once and consulted by `.contains` instead of re-scanning
        // `replaced_names` per current binding below: this scope's current
        // frame can hold many live names, and it is scanned twice.
        let replaced_set: std::collections::HashSet<&str> =
            replaced_names.iter().map(String::as_str).collect();
        let mut evicted_values: Vec<String> = self
            .bindings
            .iter_current_in(&self.scopes, scope)
            .into_iter()
            .filter(|(name, _)| replaced_set.contains(name.0.as_str()))
            .map(|(name, _)| name.0.clone())
            .collect();
        evicted_values.sort();
        // The candidate declaration owns these names, so it must not import
        // their old Val modules unqualified while GHC validates it.  Keep them
        // injected: already-compiled fragments may still need their ifaces,
        // but they are not visible providers in this new source turn.
        let visible_entries = self
            .bindings
            .iter_current_in(&self.scopes, scope)
            .into_iter()
            .filter(|(name, _)| !replaced_set.contains(name.0.as_str()))
            .collect::<Vec<_>>();
        let captured_values = visible_entries
            .iter()
            .map(|(_, entry)| entry.id.var())
            .collect::<Vec<_>>();
        let import_modules = value_import_specs(
            visible_entries
                .iter()
                .map(|(name, entry)| (name.0.clone(), entry.module)),
        );
        let inject_modules = self.live_val_modules();
        #[allow(clippy::expect_used, reason = "decl plane present")]
        let generation = self
            .lib
            .as_mut()
            .expect("decl plane present")
            .define_batch_with_receipt_and_vals_in(
                scope,
                &persistent_imports,
                receipt,
                &import_modules,
                &inject_modules,
                settlement,
            )?;
        // GHC may compile these declaration bodies later. Their exact imported
        // value environment must outlive that future use, including any saved
        // observations and the compiled slots those observations depend on.
        self.bindings.preserve_observations(&captured_values);
        for name in &replaced_names {
            self.bindings.remove_current_in(scope, name);
        }
        self.public_visibility_epochs.insert(scope, next_epoch);
        Ok(DeclarationPlaneCommit {
            generation,
            module: SessionModule::lib(generation),
            items: receipt.items.clone(),
            evicted_values,
        })
    }

    /// Root-scope [`Self::define_replacing_values_in`].
    pub fn define_replacing_values(
        &mut self,
        decl_texts: &[&str],
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
    ) -> Result<DeclarationPlaneCommit, SessionError> {
        self.define_replacing_values_in(ScopeId::ROOT, decl_texts, settlement)
    }

    /// Resolve `name` as seen FROM `scope`: local frame first, then each
    /// ancestor up to its lexical root.
    pub fn resolve_in(&self, scope: ScopeId, name: &str) -> Option<&BindingEntry> {
        self.bindings.resolve_in(&self.scopes, scope, name)
    }

    /// Scoped [`Self::current_val_modules`]: the `Val.G<g>` module per name
    /// VISIBLE at `scope` (child frames shadowing parent ones) — what a turn
    /// compiled in that scope imports unqualified.
    pub fn current_val_modules_in(&self, scope: ScopeId) -> Vec<String> {
        let mut v: Vec<String> = self
            .bindings
            .iter_current_in(&self.scopes, scope)
            .into_iter()
            .map(|(_, entry)| entry.module.module_name())
            .collect();
        v.sort();
        v.dedup();
        v
    }

    /// How many names `scope`'s own frame currently binds (accounting class 3,
    /// per scope). `scope_binding_count(ScopeId::ROOT)` is the flat session's
    /// `current_val_modules`/`binding_names` population.
    pub fn scope_binding_count(&self, scope: ScopeId) -> usize {
        self.bindings.scope_binding_count(scope)
    }

    /// Number of persistent GC roots registered on the resident machine
    /// (accounting class 4 — the GC ROOT LEDGER, the witness that a retirement
    /// actually released what it claims). 0 before the machine bootstraps.
    pub fn persistent_roots_count(&self) -> usize {
        self.machine
            .as_ref()
            .map_or(0, PreparedEngine::persistent_roots_count)
    }

    /// Accounting class 2 — live value handles on the resident machine,
    /// 0 before the machine bootstraps.
    #[must_use]
    pub fn value_handle_count(&self) -> usize {
        self.machine
            .as_ref()
            .map_or(0, PreparedEngine::handle_count)
    }

    /// Accounting class 1, root half — the stowed roots of parked frames,
    /// 0 before the machine bootstraps.
    #[must_use]
    pub fn stowed_roots_count(&self) -> usize {
        self.machine
            .as_ref()
            .map_or(0, PreparedEngine::stowed_roots_count)
    }

    /// Accounting class 1, frame half — the parked continuations, whichever
    /// engine. Always equal to [`Self::stowed_roots_count`] at quiescence.
    #[must_use]
    pub fn parked_count(&self) -> usize {
        self.machine
            .as_ref()
            .map_or(0, PreparedEngine::parked_count)
    }

    /// Retire `scope` and its whole subtree: drop each scope's binding-store
    /// frame and RELEASE the GC roots those bindings solely owned.
    ///
    /// Walks [`ScopeTree::retire`]'s deepest-first order so a child's frames
    /// are gone before its parent's, drains each frame
    /// ([`BindingTable::drain_scope`]), and for every drained entry applies the
    /// **sole-ownership rule**: its root is deregistered
    /// ([`PreparedEngine::retire_scope_root`]) only when no OTHER live
    /// `BindingEntry` — in any scope, including the not-yet-drained ancestors
    /// of this same retirement — holds the same slot address, and no live
    /// `ValueHandle` still does.
    ///
    /// That rule is what makes the escaped-closure case safe: a value produced
    /// in a child and mounted into a PARENT-scope binding is still owned by
    /// that surviving entry when the child retires, so its root stays
    /// registered and its captured heap subgraph stays traced transitively.
    ///
    /// Retiring ROOT, or a scope that is already retired, is a no-op returning
    /// an all-zero receipt.
    ///
    /// # What this reclaims
    /// Releasing each solely-owned root invokes the machine's quiescent
    /// retirement collector. That pass compacts unreachable old space and
    /// sweeps unreachable external payloads while retaining storage reachable
    /// from every remaining root. The returned receipt accounts names and root
    /// registrations; it is not a byte-reclamation receipt.
    pub fn retire_scope(&mut self, scope: ScopeId) -> ScopeRetirement {
        let owner = self.admission_owner().clone();
        owner.with_source_transition(|_| {
            self.retire_scope_exclusive(
                scope,
                super::admission::ScopeSourceRetirement::RetireSourceAdmission,
            )
        })
    }

    /// Automatic lexical abandonment releases resources without cutting off a
    /// source token still held by installed provenance or an admitted operation.
    pub(super) fn release_lexical_scope_resources(&mut self, scope: ScopeId) -> ScopeRetirement {
        let owner = self.admission_owner().clone();
        owner.with_source_transition(|_| {
            self.retire_scope_exclusive(
                scope,
                super::admission::ScopeSourceRetirement::PreserveHeldSourceAdmission,
            )
        })
    }

    pub(super) fn retire_scope_exclusive(
        &mut self,
        scope: ScopeId,
        retirement: super::admission::ScopeSourceRetirement,
    ) -> ScopeRetirement {
        let retire_source =
            retirement == super::admission::ScopeSourceRetirement::RetireSourceAdmission;
        let roots_before = self.persistent_roots_count();
        let doomed = self.scopes.retire(scope);
        // Lexical abandonment may already have released the scope while actual
        // installed code still retains its original-source token.
        if retire_source && doomed.is_empty() && !scope.is_root() {
            self.retire_source_admission(scope);
        }
        let mut receipt = ScopeRetirement {
            scopes_retired: doomed.len(),
            bindings_retired: 0,
            roots_released: 0,
        };
        let mut retired = Vec::new();
        let mut source_instances = Vec::new();
        for dead in &doomed {
            if retire_source {
                self.retire_source_admission(*dead);
            } else {
                self.invalidate_lexical_scope_custody(*dead);
                self.release_unheld_original_source_record(*dead);
            }
            if let Some(lib) = self.lib.as_mut() {
                lib.tips.remove(dead);
            }
            self.compile_views.lock().remove(dead);
            let drained = self.bindings.drain_scope_with_sources(*dead);
            retired.extend(drained.bindings);
            source_instances.extend(drained.source_instances);
        }
        Self::settle_native_domain_retirements(&mut self.bindings, self.machine.as_mut());
        retired.extend(self.bindings.collect_observations());
        receipt.bindings_retired = retired.len();
        receipt.roots_released = self.release_binding_roots(retired)
            + self.release_source_instance_roots(source_instances);
        debug_assert_eq!(
            roots_before - self.persistent_roots_count(),
            receipt.roots_released,
            "retire_scope receipt must be witnessed by the GC root ledger",
        );
        receipt
    }

    fn workbench_imports_in(&self, scope: ScopeId) -> SourceImports {
        self.lib
            .as_ref()
            .map_or_else(SourceImports::new, |lib| lib.workbench_imports_in(scope))
    }
}

// ---------------------------------------------------------------------------
// MachineLease — the only way to move a session's machine onto another thread
// ---------------------------------------------------------------------------

/// An exclusive, scoped loan of a [`PersistentSession`]'s machine, minted by
/// [`PersistentSession::lease_machine`]. The lease mutably borrows the session
/// it came from for its entire lifetime, so the session's machine slot cannot
/// be observed or touched by anything else while the lease is outstanding, and
/// on `Drop` it restores EXACTLY the machine it took — never an arbitrary one,
/// and never into a different session. There is no public constructor and no
/// public field: the empty-slot state this replaces (the audited
/// `take_machine`/`restore_machine` pair) is not reachable through any safe
/// call, by construction rather than by convention.
pub struct MachineLease<'a> {
    session: &'a mut PersistentSession,
    machine: Option<PreparedEngine>,
}

// The exclusive-borrow guarantee this type exists for ("the session's machine
// slot cannot be observed or touched by anything else while the lease is
// outstanding") is a `&mut` the borrow checker already enforces — a
// `#[derive(Clone)]` could never actually compile against the `&'a mut
// PersistentSession` field as written, but a future refactor that swapped
// that field for something Clone-able (e.g. an `Rc`/raw pointer) would make
// the derive compile silently, losing the guarantee this pin exists to catch.
static_assertions::assert_not_impl_any!(MachineLease<'static>: Clone, Copy);

impl MachineLease<'_> {
    /// The leased machine and the session's accumulated constructor table, on
    /// loan together for a turn run on another thread. Panics if called after
    /// the lease's machine has somehow already been consumed — unreachable
    /// through this type's own API, kept as a `debug_assert`-strength backstop
    /// rather than an `unwrap` a reviewer has to re-verify by hand.
    pub fn parts(&mut self) -> (&mut PreparedEngine, &DataConTable) {
        #[allow(
            clippy::expect_used,
            reason = "lease holds its machine for its whole lifetime"
        )]
        let machine = self
            .machine
            .as_mut()
            .expect("lease holds its machine for its whole lifetime");
        let table = self.session.session_table();
        (machine, table)
    }
}

impl Drop for MachineLease<'_> {
    fn drop(&mut self) {
        if let Some(machine) = self.machine.take() {
            self.session.machine = Some(machine);
        }
    }
}

/// What a [`PersistentSession::retire_scope`] actually released — counts, not
/// booleans, so a caller can assert the accounting rather than trust it.
///
/// `roots_released` is the number of persistent GC roots deregistered, and it
/// is exactly the drop a caller must observe in
/// [`PersistentSession::persistent_roots_count`] across the call. This includes
/// source-instance registrations as well as solely owned binding handles.
/// A binding whose handle is still owned by a survivor retires its name without
/// releasing its root.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct ScopeRetirement {
    /// Scopes removed from the tree — the retired scope plus every live
    /// descendant.
    pub scopes_retired: usize,
    /// `live` entries evicted across all of those scopes' frames, shadowed
    /// older gens included.
    pub bindings_retired: usize,
    /// Persistent GC roots deregistered from bindings and source instances.
    pub roots_released: usize,
}

#[cfg(test)]
mod staged_interface_tests {
    use super::*;

    #[test]
    fn uncommitted_interface_creation_is_removed_on_drop() {
        let root = tempfile::tempdir().unwrap();
        let path = root
            .path()
            .join(SessionModule::val(Generation(411)).relative_hi_path());
        let staged = stage_interface_file(path.clone(), b"checked interface").unwrap();
        assert!(staged.is_some());
        assert_eq!(std::fs::read(&path).unwrap(), b"checked interface");
        drop(staged);
        assert!(!path.exists());
    }

    #[test]
    fn committed_interface_creation_survives_drop() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("checked.hi");
        let mut staged = stage_interface_file(path.clone(), b"checked interface")
            .unwrap()
            .unwrap();
        staged.committed = true;
        drop(staged);
        assert_eq!(std::fs::read(path).unwrap(), b"checked interface");
    }

    #[test]
    fn identical_preexisting_interface_is_preserved_without_cleanup_lease() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("checked.hi");
        std::fs::write(&path, b"checked interface").unwrap();
        let before = std::fs::metadata(&path).unwrap().ino();
        let staged = stage_interface_file(path.clone(), b"checked interface").unwrap();
        assert!(staged.is_none());
        drop(staged);
        assert_eq!(std::fs::metadata(&path).unwrap().ino(), before);
        assert_eq!(std::fs::read(path).unwrap(), b"checked interface");
    }

    #[test]
    fn conflicting_preexisting_interface_is_rejected_and_preserved() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("checked.hi");
        std::fs::write(&path, b"original immutable interface").unwrap();
        let error = stage_interface_file(path.clone(), b"different interface")
            .err()
            .unwrap();
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidData);
        assert_eq!(
            std::fs::read(path).unwrap(),
            b"original immutable interface"
        );
    }

    #[test]
    fn interface_staging_rejects_blocked_directory_before_creating_file() {
        let root = tempfile::tempdir().unwrap();
        let parent = root.path().join("not-a-directory");
        std::fs::write(&parent, b"blocker").unwrap();
        let path = parent.join("checked.hi");
        assert!(stage_interface_file(path.clone(), b"checked interface").is_err());
        assert!(!path.exists());
        assert_eq!(std::fs::read(parent).unwrap(), b"blocker");
    }

    #[test]
    fn interface_cleanup_preserves_replacement_file() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("checked.hi");
        let staged = stage_interface_file(path.clone(), b"checked interface").unwrap();
        std::fs::remove_file(&path).unwrap();
        std::fs::write(&path, b"replacement").unwrap();
        drop(staged);
        assert_eq!(std::fs::read(path).unwrap(), b"replacement");
    }

    #[test]
    fn mount_cancellation_observes_invocation_before_bootstrap_and_exact_realm() {
        let mut session = PersistentSession::new(None, 1024 * 1024);
        let realm = RealmId::fresh();
        let other = RealmId::fresh();
        let invocation = Arc::new(AtomicBool::new(false));
        session.replace_invocation_cancel(Some(invocation.clone()));
        assert!(!session.mount_cancelled(realm));
        invocation.store(true, Ordering::Release);
        assert!(session.mount_cancelled(realm));
        invocation.store(false, Ordering::Release);
        let entry =
            super::super::prepared::tests::rooted_publication_fixture(&mut session, "value", 412);
        session.bind(entry).unwrap();
        session
            .prepared_mut()
            .unwrap()
            .cancel_handle(realm)
            .cancel();
        assert!(session.mount_cancelled(realm));
        assert!(!session.mount_cancelled(other));
        invocation.store(true, Ordering::Release);
        assert!(session.mount_cancelled(other));
    }
}

#[cfg(test)]
pub(super) mod checkpoint_scope_tests {
    use super::*;
    use tidepool_repr::execution_schema::HomeCodeOwner;

    #[test]
    fn scoped_prepared_inventory_keeps_historical_roots_and_excludes_sibling_instances() {
        let mut session = PersistentSession::new(None, 1024 * 1024);
        let public_source = session.mint_isolated_scope_with_lease().unwrap();
        let public = public_source.scope();
        let identity = source_action(&mut session, &public_source, |session| {
            let original =
                super::super::prepared::tests::rooted_publication_fixture(session, "value", 460);
            let identity = original.value.identity.clone();
            session.bind_in(public, original).unwrap();
            identity
        });
        let private = session.mint_detached_scope(public).unwrap();
        let private_source = session.prepared_lexical_scope_lease(private).unwrap();
        source_action(&mut session, &public_source, |session| {
            let replacement =
                super::super::prepared::tests::rooted_publication_fixture(session, "value", 461);
            session.bind_in(public, replacement).unwrap();
        });
        source_action(&mut session, &private_source, |session| {
            let own =
                super::super::prepared::tests::rooted_publication_fixture(session, "value", 462);
            session.bind_in(private, own).unwrap();
        });
        let sibling = session.mint_isolated_scope_with_lease().unwrap();
        source_action(&mut session, &sibling, |session| {
            let mut foreign =
                super::super::prepared::tests::rooted_publication_fixture(session, "value", 463);
            // An equal exact Name/module in another live scope must not choose
            // that scope's distinct native CAF installation.
            foreign.module = SessionModule::val(Generation(462));
            session.bind_in(sibling.scope(), foreign).unwrap();
        });
        let inventory = session.scoped_prepared_bindings_in(private);
        assert_eq!(inventory.len(), 2);
        for (generation, expected) in [(460, Some(460)), (461, None), (462, Some(462))] {
            let entry = inventory.get(&(&identity, SessionModule::val(Generation(generation))));
            assert_eq!(entry.map(|entry| entry.id.raw()), expected);
            assert_eq!(
                entry.map(|entry| entry.id),
                session.bindings().resolve_exact_prepared_in(
                    session.scope_tree(), private, &identity, generation,
                ).map(|entry| entry.id),
            );
        }
        let own = inventory
            .get(&(&identity, SessionModule::val(Generation(462))))
            .unwrap();
        assert_eq!(
            session
                .prepared()
                .unwrap()
                .prepared_handle_of(own.value.handle.raw()),
            Some(own.value.handle),
        );
    }

    #[test]
    fn inspection_digest_observation_counts_build_without_capture_entry() {
        use tidepool_toolchain::timing::{HostWorkCounter, HostWorkObservation};
        let root = tempfile::tempdir().unwrap();
        let recovery = crate::session::recovery_test_fixture::RecoveryFixture::create(root.path());
        let mut session = publication_session(&recovery, root.path(), 419);
        let observation = HostWorkObservation::new();
        assert!(session.compile_views.lock().is_empty());
        let digest = observation.scope(|| session.compile_view_digest_in(ScopeId::ROOT).unwrap());
        let first = observation.snapshot();
        assert_eq!(first.get(HostWorkCounter::CompileViewCapture), 0);
        assert_eq!(first.get(HostWorkCounter::InjectedValueVisit), 0);
        assert_eq!(first.get(HostWorkCounter::CompileViewBuild), 1);
        assert!(first.get(HostWorkCounter::CompileViewDigestInputByte) > 0);
        let repeated = observation.scope(|| session.compile_view_digest_in(ScopeId::ROOT).unwrap());
        assert_eq!(digest, repeated);
        assert_eq!(
            observation
                .snapshot()
                .get(HostWorkCounter::CompileViewBuild),
            1
        );
        assert_eq!(
            observation
                .snapshot()
                .get(HostWorkCounter::CompileViewDigestInputByte),
            first.get(HostWorkCounter::CompileViewDigestInputByte)
        );
        let imports = super::super::SourceImports::default();
        let inputs = super::super::RuntimeCompileInputs::default();
        let before = session
            .capture_inspection_scope_in(
                ScopeId::ROOT,
                b"observation-only-source",
                &imports,
                &inputs,
                None,
                super::super::NameScope::Current,
            )
            .unwrap();
        session.reserve_value_generations(3).unwrap();
        let work = HostWorkObservation::new();
        let after = work
            .scope(|| {
                session.capture_inspection_scope_in(
                    ScopeId::ROOT,
                    b"observation-only-source",
                    &imports,
                    &inputs,
                    None,
                    super::super::NameScope::Current,
                )
            })
            .unwrap();
        assert!(
            before.provenance().same_view(&after.provenance()),
            "allocation alone cannot move the observed scope"
        );
        assert_eq!(work.snapshot().get(HostWorkCounter::CompileViewBuild), 0);
        assert_eq!(
            work.snapshot()
                .get(HostWorkCounter::CompileViewDigestInputByte),
            0
        );
    }

    #[test]
    fn inspection_scope_snapshot_defers_digest_and_retains_immutable_base() {
        use tidepool_toolchain::timing::{HostWorkCounter, HostWorkObservation};
        let root = tempfile::tempdir().unwrap();
        let recovery = crate::session::recovery_test_fixture::RecoveryFixture::create(root.path());
        let mut session = publication_session(&recovery, root.path(), 420);
        let scope = session.mint_isolated_scope();
        let imports = super::super::SourceImports::default();
        let inputs = super::super::RuntimeCompileInputs::default();
        let observed = HostWorkObservation::new();
        let snapshot = observed
            .scope(|| {
                session.capture_inspection_scope_in(
                    scope,
                    b"observation-only-source",
                    &imports,
                    &inputs,
                    None,
                    super::super::NameScope::Current,
                )
            })
            .unwrap();
        assert_eq!(
            observed
                .snapshot()
                .get(HostWorkCounter::CompileViewDigestInputByte),
            0
        );
        assert_eq!(session.compile_view_bytes_hashed.load(Ordering::Relaxed), 0);
        session.reserve_value_generations(3).unwrap();
        let repeated = session
            .capture_inspection_scope_in(
                scope,
                b"observation-only-source",
                &imports,
                &inputs,
                None,
                super::super::NameScope::Current,
            )
            .unwrap();
        assert!(Arc::ptr_eq(&snapshot.base, &repeated.base));
        session.retire_scope(scope);
        assert!(matches!(session.capture_inspection_scope_in(
            scope, b"observation-only-source", &imports, &inputs,
                None, super::super::NameScope::Current,
        ), Err(SessionError::DeadScope(dead)) if dead == scope));
        let pin = snapshot.provenance();
        assert!(session.compile_view_bytes_hashed.load(Ordering::Relaxed) > 0);
        let resolved = HostWorkObservation::new();
        let repeated_pin = resolved.scope(|| repeated.provenance());
        assert!(pin.same_view(&repeated_pin));
        assert_eq!(
            resolved
                .snapshot()
                .get(HostWorkCounter::CompileViewDigestInputByte),
            0
        );
        assert_eq!(
            resolved.snapshot().get(HostWorkCounter::CompileViewBuild),
            0
        );
    }

    #[test]
    fn inspection_key_reads_only_publication_facts_before_view_capture() {
        for count in [1, 10, 100] {
            let root = tempfile::tempdir().unwrap();
            let recovery =
                crate::session::recovery_test_fixture::RecoveryFixture::create(root.path());
            let mut session = publication_session(&recovery, root.path(), 417);
            let scope = session.mint_isolated_scope();
            let source = session.adopt_initial_notebook_scope(scope).unwrap();
            let settled = session
                .with_source_compiler_transaction(
                    source.original_source().clone(),
                    tidepool_toolchain::artifacts::CompileWorkload::Foreground,
                    crate::CompilerTransactionCancellation::new(),
                    None,
                    |_| {},
                    |session, _| {
                        for index in 0..count {
                            let entry = super::super::prepared::tests::rooted_publication_fixture(
                                session,
                                &format!("value{index}"),
                                900 + index,
                            );
                            session.bind_in(scope, entry)?;
                        }
                        Ok::<(), SessionError>(())
                    },
                )
                .unwrap();
            assert_eq!(
                settled.close(),
                &crate::CompilerTransactionClose::NotStarted
            );
            settled.into_outcome().action.unwrap();
            assert!(session.compile_views.lock().is_empty());
            let observation = tidepool_toolchain::timing::HostWorkObservation::new();
            let key = observation.scope(|| {
                let key = session.compile_view_key_in(scope).unwrap();
                for _ in 0..100 {
                    assert!(session.compile_view_key_in(scope).as_ref() == Some(&key));
                }
                key
            });
            use tidepool_toolchain::timing::HostWorkCounter;
            assert_eq!(
                observation
                    .snapshot()
                    .get(HostWorkCounter::WorldKeyFactRead),
                101
            );
            assert_eq!(
                observation
                    .snapshot()
                    .get(HostWorkCounter::CompileViewCapture),
                0
            );
            assert_eq!(
                observation
                    .snapshot()
                    .get(HostWorkCounter::InjectedValueVisit),
                0
            );
            assert!(
                session.compile_views.lock().is_empty(),
                "key reads must not prepare a view"
            );
            assert_eq!(session.compile_view_bytes_hashed.load(Ordering::Relaxed), 0);
            let prepared = observation.scope(|| session.compile_view_in(scope).unwrap());
            assert_eq!(prepared.lexical_scope(), scope);
            assert!(session.compile_view_key_in(scope).as_ref() == Some(&key));
            assert_eq!(
                observation
                    .snapshot()
                    .get(HostWorkCounter::CompileViewCapture),
                1
            );
            assert!(
                observation
                    .snapshot()
                    .get(HostWorkCounter::InjectedValueVisit)
                    > 0
            );
            assert!(
                session.compile_view_bytes_hashed.load(Ordering::Relaxed) > 0,
                "the ordinary view path must calibrate the work observation"
            );
            eprintln!("inspection fact key retained_values={count} repeated_reads=100 prepared_views=0 hashed_bytes=0");
        }
    }

    #[test]
    fn inspection_key_invalidates_same_tip_inputs_and_disables_on_exhaustion() {
        let root = tempfile::tempdir().unwrap();
        let recovery = crate::session::recovery_test_fixture::RecoveryFixture::create(root.path());
        let mut session = publication_session(&recovery, root.path(), 418);
        let scope = session.mint_isolated_scope();
        let source = session.adopt_initial_notebook_scope(scope).unwrap();
        let initial = session.compile_view_key_in(scope).unwrap();
        let tip = session.lib().scope_tip(scope);
        let settled = session
            .with_source_compiler_transaction(
                source.original_source().clone(),
                tidepool_toolchain::artifacts::CompileWorkload::Foreground,
                crate::CompilerTransactionCancellation::new(),
                None,
                |_| {},
                |session, _| {
                    let entry = super::super::prepared::tests::rooted_publication_fixture(
                        session, "value", 1010,
                    );
                    session.bind_in(scope, entry)
                },
            )
            .unwrap();
        assert_eq!(
            settled.close(),
            &crate::CompilerTransactionClose::NotStarted
        );
        settled.into_outcome().action.unwrap();
        let bound = session.compile_view_key_in(scope).unwrap();
        assert!(bound != initial);
        assert_eq!(session.lib().scope_tip(scope), tip);
        let child = session.mint_scope(scope).unwrap();
        let inherited = session.compile_view_key_in(child).unwrap();
        let settled = session
            .with_source_compiler_transaction(
                source.original_source().clone(),
                tidepool_toolchain::artifacts::CompileWorkload::Foreground,
                crate::CompilerTransactionCancellation::new(),
                None,
                |_| {},
                |session, _| {
                    let entry = super::super::prepared::tests::rooted_publication_fixture(
                        session, "value", 1011,
                    );
                    session.bind_in(scope, entry)
                },
            )
            .unwrap();
        assert_eq!(
            settled.close(),
            &crate::CompilerTransactionClose::NotStarted
        );
        settled.into_outcome().action.unwrap();
        let shadowed = session.compile_view_key_in(scope).unwrap();
        assert!(shadowed != bound);
        assert!(
            session.compile_view_key_in(child).as_ref() == Some(&inherited),
            "a captured child retains its original binding world"
        );
        let sibling = session.mint_isolated_scope();
        let sibling_source = session.adopt_initial_notebook_scope(sibling).unwrap();
        let settled = session
            .with_source_compiler_transaction(
                sibling_source.original_source().clone(),
                tidepool_toolchain::artifacts::CompileWorkload::Foreground,
                crate::CompilerTransactionCancellation::new(),
                None,
                |_| {},
                |session, _| {
                    let entry = super::super::prepared::tests::rooted_publication_fixture(
                        session,
                        "unrelated",
                        1012,
                    );
                    session.bind_in(sibling, entry)
                },
            )
            .unwrap();
        assert_eq!(
            settled.close(),
            &crate::CompilerTransactionClose::NotStarted
        );
        settled.into_outcome().action.unwrap();
        assert!(session.compile_view_key_in(scope).as_ref() == Some(&shadowed));
        session.mark_stub_generation(Generation(1013));
        let stub = session.compile_view_key_in(scope).unwrap();
        assert!(stub != shadowed);
        let epoch = session.prepare_public_visibility_advance(scope).unwrap();
        session.commit_public_visibility_advance(scope, epoch);
        assert!(session.compile_view_key_in(scope).as_ref() != Some(&stub));
        session.retire_scope(child);
        assert!(session.compile_view_key_in(child).is_none());
        session.compiler_input_revision = u64::MAX;
        assert!(session.compile_view_key_in(scope).is_some());
        session.mark_stub_generation(Generation(1014));
        assert_eq!(session.compiler_input_revision, 0);
        assert!(session.compile_view_key_in(scope).is_none());
        session.mark_stub_generation(Generation(1015));
        assert_eq!(session.compiler_input_revision, 0);
        assert!(session.compile_view_key_in(scope).is_none());
        assert_eq!(session.lib().scope_tip(scope), tip);
    }

    fn source_action<T>(
        session: &mut PersistentSession,
        source: &Arc<super::super::RuntimeLexicalScopeLease>,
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
            .unwrap();
        assert_eq!(
            settled.close(),
            &crate::CompilerTransactionClose::NotStarted
        );
        settled.into_outcome().action
    }

    #[test]
    fn scoped_view_commitment_reuses_unchanged_binding_owner_witness() {
        use std::sync::atomic::Ordering;
        for count in [1, 10, 100] {
            let dir = tempfile::tempdir().unwrap();
            let recovery =
                crate::session::recovery_test_fixture::RecoveryFixture::create(dir.path());
            let mut session = publication_session(&recovery, dir.path(), 410);
            let public = session.mint_isolated_scope();
            let scope = session.mint_detached_scope(public).unwrap();
            let source = session.adopt_initial_notebook_scope(scope).unwrap();
            source_action(&mut session, &source, |session| {
                for index in 0..count {
                    let entry = super::super::prepared::tests::rooted_publication_fixture(
                        session,
                        &format!("value{index}"),
                        410 + index,
                    );
                    session.bind_in(scope, entry).unwrap();
                }
            });
            let cached = session.scoped_compile_view_in(scope).unwrap();
            cached.digest();
            let hashed = session.compile_view_bytes_hashed.load(Ordering::Relaxed);
            for _ in 0..100 {
                assert_eq!(session.compile_view_digest_in(scope), Some(cached.digest()));
                let reader = session.compile_view_in(scope).unwrap();
                assert!(Arc::ptr_eq(&reader.projection, &cached.view.projection));
            }
            assert_eq!(
                session.compile_view_bytes_hashed.load(Ordering::Relaxed),
                hashed
            );
            assert!(Arc::ptr_eq(
                &session.scoped_compile_view_in(scope).unwrap(),
                &cached
            ));
            eprintln!(
                "scoped view bindings={count} initial_hashed_bytes={hashed} repeated_checks=100 additional_hashed_bytes=0"
            );
            session.retire_scope(scope);
            assert!(!session.compile_views.lock().contains_key(&scope));
        }
    }

    #[test]
    fn compile_view_readers_share_metadata_and_isolate_later_shadowing() {
        let dir = tempfile::tempdir().unwrap();
        let recovery = crate::session::recovery_test_fixture::RecoveryFixture::create(dir.path());
        let mut session = publication_session(&recovery, dir.path(), 417);
        let scope = session.mint_isolated_scope();
        let source = session.adopt_initial_notebook_scope(scope).unwrap();
        source_action(&mut session, &source, |session| {
            let original =
                super::super::prepared::tests::rooted_publication_fixture(session, "answer", 417);
            session.bind_in(scope, original).unwrap();
        });
        let reader = session.compile_view_in(scope).unwrap();
        let last_reader = reader.clone();
        let weak = Arc::downgrade(&reader.projection);
        assert!(Arc::ptr_eq(&reader.projection, &last_reader.projection));
        let original_imports = reader.turn_imports(&SourceImports::new());
        let staged = reader
            .clone()
            .with_staged_values(SessionModule::val(Generation(418)), ["answer".into()]);
        assert!(!Arc::ptr_eq(&reader.projection, &staged.projection));
        assert_eq!(reader.turn_imports(&SourceImports::new()), original_imports);
        assert!(!staged.is_current_for(&reader));
        source_action(&mut session, &source, |session| {
            let replacement =
                super::super::prepared::tests::rooted_publication_fixture(session, "answer", 419);
            session.bind_in(scope, replacement).unwrap();
        });
        let latest = session.compile_view_in(scope).unwrap();
        assert!(!Arc::ptr_eq(&reader.projection, &latest.projection));
        assert!(!latest.is_current_for(&reader));
        assert_eq!(
            reader.visible_values(),
            &[SessionModule::val(Generation(417))]
        );
        assert_eq!(
            latest.visible_values(),
            &[SessionModule::val(Generation(419))]
        );
        session.retire_scope(scope);
        drop(reader);
        assert!(weak.upgrade().is_some());
        drop(last_reader);
        assert!(weak.upgrade().is_none());
    }

    #[test]
    fn scoped_view_refreshes_sibling_inventory_and_counter_without_staleness() {
        let dir = tempfile::tempdir().unwrap();
        let recovery = crate::session::recovery_test_fixture::RecoveryFixture::create(dir.path());
        let mut session = publication_session(&recovery, dir.path(), 411);
        let public = session.mint_isolated_scope();
        let private = session.mint_detached_scope(public).unwrap();
        let cached = session.scoped_compile_view_in(private).unwrap();
        let initial = session.compile_view_in(private).unwrap();
        let sibling = session.mint_isolated_scope();
        let source = session.adopt_initial_notebook_scope(sibling).unwrap();
        let module = source_action(&mut session, &source, |session| {
            let entry =
                super::super::prepared::tests::rooted_publication_fixture(session, "sibling", 411);
            let module = entry.module;
            session.bind_in(sibling, entry).unwrap();
            module
        });
        session.set_val_gen(Generation(500));
        let view = session.compile_view_in(private).unwrap();
        assert_eq!(view.next_value_generation(), Generation(501));
        assert_ne!(initial.next_value_generation(), Generation(501));
        assert!(!initial.injected_values().contains(&module));
        assert!(Arc::ptr_eq(&initial.projection, &view.projection));
        assert!(Arc::ptr_eq(&view.projection, &cached.view.projection));
        assert!(view.injected_values().contains(&module));
        assert!(view.visible_values().is_empty());
        assert!(!view.reachable_values().contains(&module));
        assert_eq!(view.admission_digest(), cached.digest());
        assert!(Arc::ptr_eq(
            &session.scoped_compile_view_in(private).unwrap(),
            &cached
        ));
    }

    #[test]
    fn scoped_view_rebuilds_for_owned_binding_declaration_and_library_changes() {
        let dir = tempfile::tempdir().unwrap();
        let recovery = crate::session::recovery_test_fixture::RecoveryFixture::create(dir.path());
        let mut session = publication_session(&recovery, dir.path(), 412);
        let scope = session.mint_isolated_scope();
        let source = session.adopt_initial_notebook_scope(scope).unwrap();
        source_action(&mut session, &source, |session| {
            let entry =
                super::super::prepared::tests::rooted_publication_fixture(session, "value", 412);
            session.bind_in(scope, entry).unwrap();
        });
        let before = session.scoped_compile_view_in(scope).unwrap();
        source_action(&mut session, &source, |session| {
            let replacement =
                super::super::prepared::tests::rooted_publication_fixture(session, "value", 414);
            session.bind_in(scope, replacement).unwrap();
        });
        let rebound = session.scoped_compile_view_in(scope).unwrap();
        assert!(!Arc::ptr_eq(&before, &rebound));
        assert_ne!(before.digest(), rebound.digest());
        let turn = super::super::render::DeclTurn {
            normalized: Default::default(),
            external_imports: SourceImports::new(),
            sources: Vec::new(),
            workbench_imports: SourceImports::from_specs(["qualified Data.Set as Set"]),
            items: Vec::new(),
            value_types: BTreeMap::new(),
            retracts: Vec::new(),
            parent: None,
        };
        let generation = session.lib_mut().log.push(turn);
        session.lib_mut().set_scope_tip_in(scope, generation);
        let declared = session.scoped_compile_view_in(scope).unwrap();
        assert_ne!(declared.digest(), rebound.digest());
        // Same session/path/tip counters cannot reuse another library's cache.
        let mut replacement = SessionLib::open(
            session.lib().session_id(),
            session.lib().include_dir(),
            super::super::ModuleEnv::standalone_default(),
        )
        .unwrap();
        let generation = replacement.log.push(super::super::render::DeclTurn {
            normalized: Default::default(),
            external_imports: SourceImports::new(),
            sources: Vec::new(),
            workbench_imports: SourceImports::from_specs(["qualified Data.Map as Map"]),
            items: Vec::new(),
            value_types: BTreeMap::new(),
            retracts: Vec::new(),
            parent: None,
        });
        replacement.set_scope_tip_in(scope, generation);
        *session.lib_mut() = replacement;
        let replaced = session.scoped_compile_view_in(scope).unwrap();
        assert!(!Arc::ptr_eq(&declared, &replaced));
        assert_ne!(declared.digest(), replaced.digest());
    }

    #[test]
    fn immutable_binding_reinsertion_preserves_index_and_native_owner() {
        let mut session = PersistentSession::new(None, 1024);
        let source = session.mint_isolated_scope_with_lease().unwrap();
        let scope = source.scope();
        let (id, roots) = source_action(&mut session, &source, |session| {
            let mut entry =
                super::super::prepared::tests::rooted_publication_fixture(session, "value", 401);
            entry.scope = scope;
            let id = entry.id;
            let same = BindingEntry {
                name: entry.name.clone(),
                id: entry.id,
                module: entry.module,
                value: entry.value.clone(),
                type_display: entry.type_display.clone(),
                defining_expr: entry.defining_expr.clone(),
                scope,
            };
            session.bind_in(scope, same).unwrap();
            let revision = session.bindings.mutation_revision();
            let roots = session.persistent_roots_count();
            let live_modules = session.live_val_modules();
            session.bind_in(scope, entry).unwrap();
            assert_eq!(session.bindings.mutation_revision(), revision);
            assert_eq!(session.persistent_roots_count(), roots);
            assert_eq!(session.live_val_modules(), live_modules);
            (id, roots)
        });
        let retirement = session.retire_scope(scope);
        assert_eq!(retirement.roots_released, 1);
        assert!(session.bindings.get(id).is_none());
        assert!(session.live_val_modules().is_empty());
        assert_eq!(session.persistent_roots_count(), roots - 1);
    }

    #[test]
    fn late_binding_identity_conflict_refuses_entire_materialization_set() {
        let dir = tempfile::tempdir().unwrap();
        let recovery = crate::session::recovery_test_fixture::RecoveryFixture::create(dir.path());
        let mut session = publication_session(&recovery, dir.path(), 402);
        let existing = super::super::prepared::tests::rooted_publication_fixture(
            &mut session,
            "existing",
            402,
        );
        let id = existing.id;
        let existing_handle = existing.value.handle;
        session.bind(existing).unwrap();
        let before = session
            .public_visibility_snapshot_in(ScopeId::ROOT)
            .unwrap();
        let generation = session.lib().generation();
        let revision = session.bindings.mutation_revision();
        let first =
            super::super::prepared::tests::rooted_publication_fixture(&mut session, "first", 403);
        let first_id = first.id;
        let first_handle = first.value.handle;
        let mut conflict = super::super::prepared::tests::rooted_publication_fixture(
            &mut session,
            "conflict",
            404,
        );
        let conflict_handle = conflict.value.handle;
        conflict.id = id;
        let roots = session.persistent_roots_count();
        let durable_before = crate::session::recovery_test_fixture::domain_state(session.lib());
        assert!(matches!(
            tidepool_testing::with_settlement(|settlement| session.bind_replacing_decls(vec![first, conflict], settlement)),
            Err(SessionError::InvalidBindingIdentity(error)) if error.id == id
        ));
        assert_eq!(
            session
                .public_visibility_snapshot_in(ScopeId::ROOT)
                .unwrap(),
            before
        );
        assert_eq!(session.lib().generation(), generation);
        assert_eq!(session.bindings.mutation_revision(), revision);
        assert!(session.bindings.get(first_id).is_none());
        assert_eq!(session.persistent_roots_count(), roots - 2);
        let machine = session.prepared().unwrap();
        assert_eq!(
            machine.prepared_handle_of(existing_handle.raw()),
            Some(existing_handle)
        );
        assert!(machine.prepared_handle_of(first_handle.raw()).is_none());
        assert!(machine.prepared_handle_of(conflict_handle.raw()).is_none());
        assert_eq!(
            crate::session::recovery_test_fixture::domain_state(session.lib()),
            durable_before
        );
    }

    #[test]
    fn duplicate_binding_ids_release_new_roots_without_partial_visibility() {
        let mut session = PersistentSession::new(None, 1024);
        let first =
            super::super::prepared::tests::rooted_publication_fixture(&mut session, "first", 405);
        let id = first.id;
        let mut second =
            super::super::prepared::tests::rooted_publication_fixture(&mut session, "second", 406);
        second.id = id;
        let handles = [first.value.handle, second.value.handle];
        let roots = session.persistent_roots_count();
        let revision = session.bindings.mutation_revision();
        assert!(matches!(
            tidepool_testing::with_settlement(|settlement| session.bind_replacing_decls(vec![first, second], settlement)),
            Err(SessionError::InvalidBindingIdentity(error)) if error.id == id
        ));
        assert_eq!(session.bindings.mutation_revision(), revision);
        assert!(session.bindings.get(id).is_none());
        assert!(session.live_val_modules().is_empty());
        assert_eq!(session.persistent_roots_count(), roots - 2);
        for handle in handles {
            assert!(session
                .prepared()
                .unwrap()
                .prepared_handle_of(handle.raw())
                .is_none());
        }
    }

    fn public_owner(path: &str) -> RecoveryPublicOwner {
        RecoveryPublicOwner::new(&tidepool_repr::ActorPath::parse(path).unwrap(), 1).unwrap()
    }

    pub(in crate::session) fn publication_session(
        recovery: &crate::session::recovery_test_fixture::RecoveryFixture,
        root: &Path,
        id: u64,
    ) -> PersistentSession {
        let mut lib = SessionLib::open(
            tidepool_repr::SessionId(id),
            root.join(format!("session-{id}")),
            super::super::ModuleEnv::standalone_default(),
        )
        .unwrap();
        tidepool_testing::with_settlement(|settlement| {
            recovery.attach(
                &mut lib,
                crate::session::recovery_store::RecoveryDomainId::Session(
                    tidepool_repr::SessionId(id),
                ),
                settlement,
            )
        })
        .unwrap();
        PersistentSession::new(Some(lib), 1024)
    }

    fn bootstrap_session(
        root: &Path,
        id: u64,
    ) -> (
        PersistentSession,
        Arc<super::super::RuntimeLexicalScopeLease>,
        RecoveryPublicOwner,
    ) {
        let mut lib = SessionLib::open(
            tidepool_repr::SessionId(id),
            root.join("session"),
            super::super::ModuleEnv::standalone_default(),
        )
        .unwrap();
        let recovery = crate::session::recovery_test_fixture::RecoveryFixture::create(root);
        tidepool_testing::with_settlement(|settlement| recovery.attach_root(&mut lib, settlement))
            .unwrap();
        let mut session = PersistentSession::new(Some(lib), 1024 * 1024);
        let source = session.mint_isolated_scope_with_lease().unwrap();
        let public = source.scope();
        let owner = public_owner("root/bootstrap");
        assert!(matches!(
            session
                .initialize_durable_public_scope(owner.clone(), public)
                .unwrap(),
            PublicManifestCommit::Durable
        ));
        (session, source, owner)
    }

    fn assert_durable_execution(
        session: &mut PersistentSession,
        owner: &RecoveryPublicOwner,
        source: &Arc<super::super::RuntimeLexicalScopeLease>,
    ) {
        use crate::session::world_cell_test_support::{bootstrap_state_world_for, InputRecipe};
        let effects = tidepool_testing::effect_surface::TestEffectSurface::minimal(&[]).unwrap();
        let recipe = InputRecipe::capture(
            effects.preamble().to_owned(),
            effects.row().to_owned(),
            effects.include_paths().to_vec(),
        );
        bootstrap_state_world_for(session, &recipe, source);
        let execution = source_action(session, source, |session| {
            session.begin_durable_private_execution(owner, source.scope())
        })
        .unwrap();
        assert_eq!(execution.public_scope(), source.scope());
        assert_eq!(execution.durable_owner(), Some(owner));
    }

    #[test]
    fn durable_bootstrap_reserves_lazy_machine_before_first_installation() {
        let root = tempfile::tempdir().unwrap();
        let mut lib = SessionLib::open(
            tidepool_repr::SessionId(929),
            root.path().join("session"),
            super::super::ModuleEnv::standalone_default(),
        )
        .unwrap();
        let recovery = crate::session::recovery_test_fixture::RecoveryFixture::create(root.path());
        tidepool_testing::with_settlement(|settlement| recovery.attach_root(&mut lib, settlement))
            .unwrap();
        let mut session = PersistentSession::new(Some(lib), 1024 * 1024);
        let public = session.mint_isolated_scope();
        let source = session.adopt_initial_notebook_scope(public).unwrap();
        let owner = public_owner("root/lazy-bootstrap");
        assert!(matches!(
            session
                .initialize_durable_public_scope(owner.clone(), public)
                .unwrap(),
            PublicManifestCommit::Durable
        ));
        assert_eq!(
            session
                .public_visibility_snapshot_in(public)
                .unwrap()
                .machine_incarnation,
            None
        );
        assert!(session
            .begin_durable_public_bootstrap(public_owner("root/foreign-bootstrap"), public)
            .is_err());
        assert_eq!(
            session
                .public_visibility_snapshot_in(public)
                .unwrap()
                .machine_incarnation,
            None,
            "refused owners cannot reserve this runtime's machine identity"
        );

        let first = session
            .begin_durable_public_bootstrap(owner.clone(), public)
            .unwrap();
        let second = session
            .begin_durable_public_bootstrap(owner, public)
            .unwrap();
        let incarnation = first.initial.machine_incarnation;
        assert!(incarnation.is_some());
        assert_eq!(second.initial.machine_incarnation, incarnation);
        assert!(session.prepared_mut().is_none());

        let installed = session
            .with_source_compiler_transaction(
                source.original_source().clone(),
                tidepool_toolchain::artifacts::CompileWorkload::Foreground,
                crate::CompilerTransactionCancellation::new(),
                None,
                |_| {},
                |session, _| {
                    let binding = super::super::prepared::tests::rooted_publication_fixture(
                        session,
                        "firstInstallation",
                        929,
                    );
                    session.bind_in(public, binding)
                },
            )
            .unwrap();
        assert_eq!(
            installed.close(),
            &crate::CompilerTransactionClose::NotStarted
        );
        installed.into_outcome().action.unwrap();
        session.advance_public_visibility(public);
        assert_eq!(
            session
                .public_visibility_snapshot_in(public)
                .unwrap()
                .machine_incarnation,
            incarnation
        );
        assert!(matches!(
            session.publish_durable_public_bootstrap(first).unwrap(),
            PublicManifestCommit::Durable
        ));
        let published = session.public_visibility_snapshot_in(public).unwrap();
        assert_eq!(
            published.bindings,
            vec![("firstInstallation".into(), SessionVarId::from_extract(929))]
        );
        assert!(matches!(
            session.publish_durable_public_bootstrap(second),
            Err(SessionError::WrongPublicManifestTicket)
        ));
        drop(session);
        drop(source);
    }

    #[test]
    fn durable_bootstrap_publishes_native_visibility_before_private_admission() {
        use super::super::prepared::tests::install_source_publication_fixture;
        let root = tempfile::tempdir().unwrap();
        let (mut session, source, owner) = bootstrap_session(root.path(), 930);
        let public = source.scope();
        let seal = session
            .begin_durable_public_bootstrap(owner.clone(), public)
            .unwrap();
        let (target, added, _placement) = install_source_publication_fixture(&mut session, public);
        assert!(!added.is_empty());
        assert!(matches!(
            session.begin_durable_private_execution(&owner, public),
            Err(SessionError::InvalidDurablePublicAdmission {
                reason: super::super::DurablePublicAdmissionFailure::Epoch {
                    published: 1,
                    current: 2
                },
                ..
            })
        ));
        let before = session.public_visibility_snapshot_in(public).unwrap();
        assert!(matches!(
            session.publish_durable_public_bootstrap(seal).unwrap(),
            PublicManifestCommit::Durable
        ));
        let after = session.public_visibility_snapshot_in(public).unwrap();
        assert_eq!(after.bindings, before.bindings);
        assert_eq!(after.source_instances, before.source_instances);
        assert_eq!(after.declaration_tip, before.declaration_tip);
        assert_eq!(after.epoch, 3);
        assert_durable_execution(&mut session, &owner, &source);
        assert!(session.prepared_mut().unwrap().unpin(target));
    }

    #[test]
    fn durable_bootstrap_commit_error_fences_private_admission() {
        let root = tempfile::tempdir().unwrap();
        let (mut session, source, owner) = bootstrap_session(root.path(), 931);
        let public = source.scope();
        let seal = session
            .begin_durable_public_bootstrap(owner.clone(), public)
            .unwrap();
        source_action(&mut session, &source, |session| {
            let binding = super::super::prepared::tests::rooted_publication_fixture(
                session,
                "bootstrapResult",
                932,
            );
            session.bind_in(public, binding).unwrap();
        });
        session.advance_public_visibility(public);
        let store = session.lib().durable_graph.as_ref().unwrap().store.clone();
        store.inject_fault(crate::session::recovery_store::StoreFault::CommitError);
        assert!(matches!(
            session.publish_durable_public_bootstrap(seal).unwrap(),
            PublicManifestCommit::RecoveryRequired { .. }
        ));
        assert!(session.durable_public_readiness(&owner, public).is_err());
        assert!(store.ensure_ready().is_err());
        assert!(session.resolve_in(public, "bootstrapResult").is_some());
    }

    #[test]
    fn durable_bootstrap_foreign_runtime_and_changed_declaration_preserve_manifest() {
        let root = tempfile::tempdir().unwrap();
        let foreign_root = tempfile::tempdir().unwrap();
        let (mut session, source, owner) = bootstrap_session(root.path(), 933);
        let public = source.scope();
        let (mut foreign, _foreign_source, _) = bootstrap_session(foreign_root.path(), 934);
        let seal = session
            .begin_durable_public_bootstrap(owner.clone(), public)
            .unwrap();
        let original = crate::session::recovery_test_fixture::domain_state(foreign.lib());
        assert!(matches!(
            foreign.publish_durable_public_bootstrap(seal),
            Err(SessionError::WrongPublicManifestTicket)
        ));
        assert_eq!(
            crate::session::recovery_test_fixture::domain_state(foreign.lib()),
            original
        );
        let seal = session
            .begin_durable_public_bootstrap(owner.clone(), public)
            .unwrap();
        let original = crate::session::recovery_test_fixture::domain_state(session.lib());
        session.lib_mut().set_scope_tip_in(public, Generation(99));
        assert!(matches!(
            session.publish_durable_public_bootstrap(seal),
            Err(SessionError::WrongPublicManifestTicket)
        ));
        assert_eq!(
            crate::session::recovery_test_fixture::domain_state(session.lib()),
            original
        );
    }

    #[test]
    fn durable_bootstrap_transaction_refusal_keeps_published_surface_and_blocks_admission() {
        let root = tempfile::tempdir().unwrap();
        let (mut session, source, owner) = bootstrap_session(root.path(), 935);
        let public = source.scope();
        let seal = session
            .begin_durable_public_bootstrap(owner.clone(), public)
            .unwrap();
        let original = crate::session::recovery_test_fixture::domain_state(session.lib());
        session.advance_public_visibility(public);
        let store = session.lib().durable_graph.as_ref().unwrap().store.clone();
        store.inject_fault(crate::session::recovery_store::StoreFault::BeforeCommit);
        assert!(matches!(
            session.publish_durable_public_bootstrap(seal).unwrap(),
            PublicManifestCommit::Refused { .. }
        ));
        assert_eq!(
            crate::session::recovery_test_fixture::domain_state(session.lib()),
            original
        );
        assert!(matches!(
            session.begin_durable_private_execution(&owner, public),
            Err(SessionError::InvalidDurablePublicAdmission {
                reason: super::super::DurablePublicAdmissionFailure::Epoch {
                    published: 1,
                    current: 2
                },
                ..
            })
        ));
    }

    fn selected_sources(session: &PersistentSession, scope: ScopeId) -> Vec<SourceInstanceLease> {
        session
            .bindings
            .selected_source_instances_in(&session.scopes, scope)
            .into_iter()
            .map(|lease| match lease {
                NativeInstanceLease::Home(home) => home,
                NativeInstanceLease::Package(_) => panic!("HOME fixture selected package custody"),
            })
            .collect()
    }

    fn mint_fixture_origin(session: &mut PersistentSession, scope: ScopeId, owner: HomeCodeOwner) {
        mint_fixture_origin_with_custody(session, scope, owner, &[]);
    }

    fn mint_fixture_origin_with_custody(
        session: &mut PersistentSession,
        scope: ScopeId,
        owner: HomeCodeOwner,
        retained: &[SessionVarId],
    ) {
        let mut origin = session
            .bindings
            .prepare_source_owner_origin_in(&session.scopes, scope, owner)
            .unwrap();
        let changes = session
            .bindings
            .prepare_declaration_binding_changes_with_custody_in(
                &session.scopes,
                scope,
                &mut origin,
                &[],
                &[],
                retained,
            )
            .unwrap();
        session
            .bindings
            .reserve_declaration(&session.scopes, Some(origin), changes)
            .unwrap()
            .commit();
    }

    fn assert_unrelated_certified_turn_admitted(
        session: &mut PersistentSession,
        scope: ScopeId,
    ) -> Option<std::sync::Arc<super::super::RuntimeLexicalScopeLease>> {
        use std::collections::BTreeSet;
        let before = session
            .bindings()
            .source_instances_in(session.scope_tree(), scope)
            .into_iter()
            .map(|lease| (lease.instance(), lease.value()))
            .collect::<BTreeSet<_>>();
        let targets = super::super::prepared::tests::compile_source_publication_fixture();
        let (program, added, placement) = super::super::prepared::tests::install_runtime_fixture_in(
            session, scope, targets, "result",
        );
        assert!(
            !added.is_empty(),
            "unselected custody must not silently select a prior instance"
        );
        assert!(added
            .selected_keys()
            .iter()
            .all(|key| !before.contains(&(key.instance, key.value))));
        assert!(session.retire_failed_turn_source_instances(scope, &added));
        assert!(session.prepared_mut().unwrap().unpin(program));
        let after = session
            .bindings()
            .source_instances_in(session.scope_tree(), scope)
            .into_iter()
            .map(|lease| (lease.instance(), lease.value()))
            .collect::<BTreeSet<_>>();
        assert_eq!(after, before);
        placement
    }

    #[test]
    fn binding_publication_retains_independent_source_instances_without_selecting_them() {
        let targets = super::super::prepared::tests::compile_source_publication_fixture();
        let install = |session: &mut PersistentSession, scope| {
            super::super::prepared::tests::install_runtime_fixture_in(
                session, scope, targets, "result",
            )
        };
        let root = tempfile::tempdir().unwrap();
        let recovery = crate::session::recovery_test_fixture::RecoveryFixture::create(root.path());
        let mut session = publication_session(&recovery, root.path(), 821);
        let public = session.mint_scope(ScopeId::ROOT).unwrap();
        let a = session.mint_detached_scope(public).unwrap();
        let b = session.mint_detached_scope(public).unwrap();
        let owner = public_owner("root/source-selection");
        session
            .bind_durable_public_scope(owner.clone(), public)
            .unwrap();
        let (target_a, keys_a, _placement_a) = install(&mut session, a);
        let (target_b, keys_b, _placement_b) = install(&mut session, b);
        let (keys_a, keys_b) = (keys_a.selected_keys(), keys_b.selected_keys());
        assert!(!keys_a.is_empty());
        assert_eq!(keys_b.len(), keys_a.len());
        let combined = keys_a.len() + keys_b.len();
        assert_ne!(keys_a[0].instance, keys_b[0].instance);
        let external = session.mint_detached_scope(ScopeId::ROOT).unwrap();
        assert!(session.retain_scope_dependencies(a, external));
        assert!(session.retain_scope_dependencies(b, external));
        assert_eq!(
            session
                .bindings
                .source_instances_in(&session.scopes, external)
                .len(),
            combined
        );
        assert!(selected_sources(&session, external).is_empty());
        let _external_placement = assert_unrelated_certified_turn_admitted(&mut session, external);
        assert_eq!(session.retire_scope(external).roots_released, 0);
        let capture_a = session.mint_detached_scope(a).unwrap();
        let capture_b = session.mint_detached_scope(b).unwrap();
        // A detached view inherits the donor's source admission. The two
        // captures that will execute after retirement need independent issuers
        // while both donors are still live.
        let _issuer_a = session
            .adopt_initial_notebook_scope_with_source(capture_a, None)
            .unwrap();
        let _issuer_b = session
            .adopt_initial_notebook_scope_with_source(capture_b, None)
            .unwrap();
        let borrowed = session.mint_detached_scope(a).unwrap();
        let borrowed_lease = session.prepared_lexical_scope_lease(borrowed).unwrap();
        for (scope, capture, keys) in [(a, capture_a, &keys_a), (b, capture_b, &keys_b)] {
            let frozen = session.public_visibility_snapshot_in(capture).unwrap();
            let publication = session
                .snapshot_publication(owner.clone(), public, scope, vec![], keys.to_vec())
                .unwrap();
            assert!(std::ptr::eq(
                &*frozen.source_instances,
                &*publication.semantic.expected_private().source_instances,
            ));
            let staged = publication.stage().unwrap();
            assert!(matches!(
                session
                    .attempt_public_manifest(staged, &PublicationDecision::new())
                    .map(crate::session::settled_manifest_attempt)
                    .unwrap(),
                PublicManifestCommit::Durable
            ));
            let current = session.public_visibility_snapshot_in(scope).unwrap();
            assert!(std::ptr::eq(
                &*frozen.source_instances,
                &*current.source_instances
            ));
        }
        assert_eq!(
            session
                .bindings
                .source_instances_in(&session.scopes, public)
                .len(),
            combined
        );
        assert!(selected_sources(&session, public).is_empty());
        let prior = session
            .lib()
            .durable_graph
            .as_ref()
            .unwrap()
            .graph
            .resident_surface(&owner)
            .unwrap();
        assert_eq!(prior.source_instances.len(), combined);
        let mut overlapping = keys_a.to_vec();
        overlapping.reverse();
        overlapping.extend_from_slice(&keys_a);
        let unchanged = session
            .snapshot_publication(owner.clone(), public, a, vec![], overlapping)
            .unwrap();
        assert_eq!(
            unchanged.source_keys,
            unchanged.semantic.expected_private().source_instances
        );
        let before = session.public_visibility_snapshot_in(public).unwrap();
        assert!(std::ptr::eq(
            &*before.source_instances,
            &*unchanged.semantic.expected_public.source_instances,
        ));
        let crate::session::PublicPublicationBaseline::Durable(overlay) = &unchanged.target else {
            panic!("expected a durable source update")
        };
        assert!(overlay.binding_writes.is_empty());
        assert!(
            prior
                .source_instances
                .ptr_eq(&overlay.final_source_instances),
            "overlapping promotions must reuse the unchanged source map"
        );
        let staged = unchanged.stage().unwrap();
        assert_eq!(
            staged.recovery_work(),
            crate::session::RecoveryPublicationWork::default()
        );

        // A stale claim at the same coordinate, another machine's row and
        // absent keys must all be repaired from the current native leases.
        let mut stale = (*prior).clone();
        let mut first = prior.source_instances.keys().next().unwrap().clone();
        stale.source_instances.remove(&first);
        let mut foreign = first.clone();
        foreign.machine_incarnation ^= 1;
        stale.source_instances.insert(foreign, ());
        match &mut first.binding {
            super::super::recovery::RecoveryNativeBinding::Home { binder, .. }
            | super::super::recovery::RecoveryNativeBinding::Package { binder, .. } => {
                binder.occurrence.push_str("_stale")
            }
        }
        stale.source_instances.insert(first, ());
        let live = session
            .public_visibility_snapshot_in(public)
            .unwrap()
            .source_instances;
        let repaired = session
            .recovery_source_instances(Some(&stale), &live, &[])
            .unwrap();
        assert_eq!(repaired, prior.source_instances);
        let reduced = session
            .recovery_source_instances(Some(&prior), &live[1..], &[])
            .unwrap();
        let rebuilt = session
            .recovery_source_instances(None, &live[1..], &[])
            .unwrap();
        assert_eq!(reduced, rebuilt);
        assert_eq!(reduced.len(), combined - 1);
        let _public_placement = assert_unrelated_certified_turn_admitted(&mut session, public);
        assert!(session.prepared_mut().unwrap().unpin(target_a));
        assert!(session.prepared_mut().unwrap().unpin(target_b));
        assert_eq!(session.retire_scope(a).roots_released, 0);
        assert_eq!(session.retire_scope(b).roots_released, 0);
        assert!(matches!(
            borrowed_lease.validate_lexical_issuer(),
            Err(super::super::SourceAdmissionError::StaleSourceLease)
        ));
        assert_eq!(session.retire_scope(borrowed).roots_released, 0);
        let mut capture_placements = Vec::new();
        for (capture, original) in [(capture_a, &keys_a), (capture_b, &keys_b)] {
            let (reused, added, placement) = install(&mut session, capture);
            capture_placements.push(placement);
            assert!(added.is_empty());
            assert!(selected_sources(&session, capture)
                .iter()
                .all(|lease| original
                    .iter()
                    .any(|key| key.instance == lease.instance() && key.value == lease.value())));
            assert!(session.prepared_mut().unwrap().unpin(reused));
        }
        let fresh = session.mint_detached_scope(public).unwrap();
        let (fresh_target, fresh_keys, _placement_fresh) = install(&mut session, fresh);
        let fresh_keys = fresh_keys.selected_keys();
        assert_eq!(fresh_keys.len(), keys_a.len());
        assert!(fresh_keys.iter().all(|key| !keys_a
            .iter()
            .chain(keys_b.iter())
            .any(|old| old.instance == key.instance)));
        assert!(session.prepared_mut().unwrap().unpin(fresh_target));
        assert_eq!(session.retire_scope(fresh).roots_released, fresh_keys.len());
        assert_eq!(session.retire_scope(capture_a).roots_released, 0);
        assert_eq!(session.retire_scope(capture_b).roots_released, 0);
        assert_eq!(session.retire_scope(public).roots_released, combined);
        session
            .prepared_mut()
            .unwrap()
            .quiesce_and_collect_now()
            .unwrap();
        assert_eq!(session.residency().unwrap().programs, 0);
        assert_eq!(session.persistent_roots_count(), 0);
    }

    #[test]
    fn authored_source_selection_preserves_late_group_support_after_binding_publication() {
        use super::super::prepared::tests::{
            authored_domain_fixture, authored_domain_owner, install_runtime_fixture_in,
        };
        use tidepool_repr::native_code::NativeCodeBody;

        let targets = authored_domain_fixture();
        let root = tempfile::tempdir().unwrap();
        let recovery = crate::session::recovery_test_fixture::RecoveryFixture::create(root.path());
        let mut session = publication_session(&recovery, root.path(), 822);
        let public = session.mint_scope(ScopeId::ROOT).unwrap();
        let authored = session.mint_detached_scope(public).unwrap();
        let unrelated = session.mint_detached_scope(public).unwrap();
        let (target_a, keys_a, _placement_a) =
            install_runtime_fixture_in(&mut session, authored, targets, "dFirst");
        let (target_b, keys_b, _placement_b) =
            install_runtime_fixture_in(&mut session, unrelated, targets, "dFirst");
        let (keys_a, keys_b) = (keys_a.selected_keys(), keys_b.selected_keys());
        assert!(session.retain_scope_dependencies(unrelated, authored));
        let authored_custody = session
            .public_visibility_snapshot_in(authored)
            .unwrap()
            .source_instances;
        assert!(!keys_a.is_empty());
        assert_eq!(authored_custody.len(), keys_a.len() + keys_b.len());
        assert_eq!(selected_sources(&session, authored).len(), keys_a.len());
        let owner = authored_domain_owner("SourceDomainD");
        mint_fixture_origin(&mut session, authored, owner.clone());
        let authored_promotion = session
            .bindings
            .prepare_authored_source_publication_in(
                &session.scopes,
                authored,
                public,
                &[],
                &authored_custody,
                std::slice::from_ref(&owner),
            )
            .unwrap();
        session
            .bindings
            .reserve_promotion(&session.scopes, authored_promotion)
            .unwrap()
            .commit();
        let custody = session
            .bindings
            .prepare_exact_publication_in(&session.scopes, unrelated, public, &[], &keys_b)
            .unwrap();
        session
            .bindings
            .reserve_promotion(&session.scopes, custody)
            .unwrap()
            .commit();
        assert_eq!(
            session
                .bindings
                .source_instances_in(&session.scopes, public)
                .len(),
            keys_a.len() + keys_b.len()
        );
        assert_eq!(selected_sources(&session, public).len(), keys_a.len());
        let later = session.mint_detached_scope(public).unwrap();
        let (late_target, late_keys, _placement_late) =
            install_runtime_fixture_in(&mut session, later, targets, "dLater");
        let late_keys = late_keys.selected_keys();
        // GHC can float helpers out of d2. Every new root must come from
        // the exact D products acquired by dLater, never a fresh support CAF.
        let mut expected = Vec::new();
        for acquired in targets.artifacts.targets["dLater"]
            .linked_native_target()
            .unwrap()
            .acquired()
        {
            let code = acquired.code();
            if matches!(code.body(), NativeCodeBody::Home(body) if body.owner() == &owner) {
                expected.extend(
                    code.body()
                        .exported_values()
                        .map(|(symbol, value)| (code.id(), value, symbol.clone())),
                );
            }
        }
        let mut installed: Vec<_> = late_keys
            .iter()
            .map(|key| {
                let lease = session.bindings.native_instance(key).unwrap();
                (lease.binding_key(), key.value, lease.export().clone())
            })
            .collect();
        expected.sort_unstable();
        installed.sort_unstable();
        assert_eq!(installed, expected);
        assert_eq!(
            installed
                .iter()
                .filter(|(_, _, symbol)| symbol.occurrence == "d2")
                .count(),
            1
        );
        let mut selected: Vec<_> = session
            .bindings
            .selected_source_instances_in(&session.scopes, later)
            .iter()
            .map(SourceLeaseKey::of)
            .collect();
        let mut exact_keys: Vec<_> = keys_a.iter().chain(late_keys.iter()).cloned().collect();
        selected.sort_unstable();
        exact_keys.sort_unstable();
        assert_eq!(selected, exact_keys);
        for target in [target_a, target_b, late_target] {
            assert!(session.prepared_mut().unwrap().unpin(target));
        }
        for scope in [authored, unrelated, later, public] {
            session.retire_scope(scope);
        }
        session
            .prepared_mut()
            .unwrap()
            .quiesce_and_collect_now()
            .unwrap();
        assert_eq!(session.residency().unwrap().programs, 0);
    }

    #[test]
    fn conflicting_authored_source_selection_refuses_before_machine_changes() {
        use super::super::prepared::tests::install_source_publication_fixture;
        let root = tempfile::tempdir().unwrap();
        let recovery = crate::session::recovery_test_fixture::RecoveryFixture::create(root.path());
        let mut session = publication_session(&recovery, root.path(), 823);
        let public = session.mint_scope(ScopeId::ROOT).unwrap();
        let a = session.mint_detached_scope(public).unwrap();
        let b = session.mint_detached_scope(public).unwrap();
        let (target_a, keys_a, _placement_a) = install_source_publication_fixture(&mut session, a);
        let (target_b, keys_b, _placement_b) = install_source_publication_fixture(&mut session, b);
        let owner = selected_sources(&session, a)[0].owner().clone();
        for scope in [a, b] {
            mint_fixture_origin(&mut session, scope, owner.clone());
        }
        let accepted = session
            .bindings
            .prepare_authored_source_publication_in(
                &session.scopes,
                a,
                public,
                &[],
                &keys_a.selected_keys(),
                &[owner.clone()],
            )
            .unwrap();
        session
            .bindings
            .reserve_promotion(&session.scopes, accepted)
            .unwrap()
            .commit();
        let before = session.residency().unwrap();
        let revision = session.bindings.mutation_revision();
        assert!(matches!(
            session.bindings.prepare_authored_source_publication_in(
                &session.scopes,
                b,
                public,
                &[],
                &keys_b.selected_keys(),
                &[owner]
            ),
            Err(tidepool_codegen::binding_table::BindingPromotionError::ConflictingSourceOrigin)
        ));
        assert_eq!(session.residency().unwrap(), before);
        assert_eq!(session.bindings.mutation_revision(), revision);
        for target in [target_a, target_b] {
            assert!(session.prepared_mut().unwrap().unpin(target));
        }
        for scope in [a, b, public] {
            session.retire_scope(scope);
        }
        session
            .prepared_mut()
            .unwrap()
            .quiesce_and_collect_now()
            .unwrap();
        assert_eq!(session.residency().unwrap().programs, 0);
    }

    #[test]
    fn authored_publication_keeps_exact_hidden_binding_custody_without_visible_aliases() {
        use super::super::prepared::tests::{
            install_source_publication_fixture, rooted_publication_fixture,
        };
        use tidepool_toolchain::artifact_inventory::{ArtifactId, NativeBindingRequirement};
        let root = tempfile::tempdir().unwrap();
        let recovery = crate::session::recovery_test_fixture::RecoveryFixture::create(root.path());
        let mut session = publication_session(&recovery, root.path(), 825);
        let public = session.mint_scope(ScopeId::ROOT).unwrap();
        let private = session.mint_detached_scope(public).unwrap();
        let sibling = session.mint_detached_scope(public).unwrap();
        let (target, keys, placement) = install_source_publication_fixture(&mut session, private);
        let private_source = placement.expect("private placement");
        let sibling_source = session.prepared_lexical_scope_lease(sibling).unwrap();
        let owner = selected_sources(&session, private)[0].owner().clone();
        let bind = |session: &mut PersistentSession, scope, name: &str, generation| {
            let binding = rooted_publication_fixture(session, name, generation);
            let requirement = NativeBindingRequirement {
                artifact_id: ArtifactId([1; 32]),
                identity: binding.value.identity.clone(),
                generation: binding.module.gen.0,
            };
            let observed = (binding.id, binding.value.handle, requirement);
            session.bind_in(scope, binding).unwrap();
            observed
        };
        let ((old_id, old_handle, requirement), shadow_id, unrelated_id) =
            source_action(&mut session, &private_source, |session| {
                let old = bind(session, private, "captured", 826);
                let (shadow, ..) = bind(session, private, "captured", 827);
                let (unrelated, ..) = bind(session, private, "unused", 828);
                (old, shadow, unrelated)
            });
        let (foreign_id, _, foreign_requirement) =
            source_action(&mut session, &sibling_source, |session| {
                bind(session, sibling, "foreign", 829)
            });
        let before = session.bindings.mutation_revision();
        for invalid in [
            foreign_requirement,
            NativeBindingRequirement {
                generation: 9999,
                ..requirement.clone()
            },
            NativeBindingRequirement {
                identity: SymbolIdentity {
                    module: "wrong-owner".into(),
                    ..requirement.identity.clone()
                },
                ..requirement.clone()
            },
        ] {
            assert!(matches!(
                session.resolve_native_binding_custody(private, &[invalid]),
                Err(SessionError::InvalidPublicBindingPromotion(
                    tidepool_codegen::binding_table::BindingPromotionError::MissingOrForeignBinding
                ))
            ));
        }
        assert!(matches!(
            session.resolve_native_binding_custody(public, std::slice::from_ref(&requirement)),
            Err(SessionError::InvalidPublicBindingPromotion(
                tidepool_codegen::binding_table::BindingPromotionError::MissingOrForeignBinding
            ))
        ));
        let mut foreign_origin = session
            .bindings
            .prepare_source_owner_origin_in(&session.scopes, private, owner.clone())
            .unwrap();
        assert!(matches!(
            session
                .bindings
                .prepare_declaration_binding_changes_with_custody_in(
                    &session.scopes,
                    private,
                    &mut foreign_origin,
                    &[],
                    &[],
                    &[foreign_id],
                ),
            Err(tidepool_codegen::binding_table::BindingPromotionError::MissingOrForeignBinding)
        ));
        assert_eq!(session.bindings.mutation_revision(), before);
        mint_fixture_origin_with_custody(&mut session, private, owner.clone(), &[old_id]);
        let publication_revision = session.bindings.mutation_revision();
        let custody = session
            .resolve_native_binding_custody(private, std::slice::from_ref(&requirement))
            .unwrap();
        assert_eq!(custody, vec![old_id]);
        let prepared = session
            .bindings
            .prepare_authored_source_publication_in(
                &session.scopes,
                private,
                public,
                &[shadow_id],
                &keys.selected_keys(),
                &[owner],
            )
            .unwrap();
        assert_eq!(session.bindings.mutation_revision(), publication_revision);
        session
            .bindings
            .reserve_promotion(&session.scopes, prepared)
            .unwrap()
            .commit();
        assert_eq!(
            session
                .bindings
                .resolve_in(&session.scopes, public, "captured")
                .unwrap()
                .id,
            shadow_id
        );
        assert!(session
            .bindings
            .resolve_in(&session.scopes, public, "unused")
            .is_none());
        assert!(session.prepared_mut().unwrap().unpin(target));
        session.retire_scope(private);
        assert!(session.bindings.get(unrelated_id).is_none());
        assert_eq!(
            session.bindings.get(old_id).unwrap().value.handle,
            old_handle
        );
        assert_eq!(
            session
                .prepared()
                .unwrap()
                .prepared_handle_of(old_handle.raw()),
            Some(old_handle)
        );
        assert_eq!(
            session
                .resolve_native_binding_custody(public, std::slice::from_ref(&requirement))
                .unwrap(),
            vec![old_id]
        );
        session.retire_scope(sibling);
        session.retire_scope(public);
        assert!(session.bindings.get(old_id).is_none());
        assert!(session.bindings.get(shadow_id).is_none());
        assert_eq!(
            session
                .prepared()
                .unwrap()
                .prepared_handle_of(old_handle.raw()),
            None
        );
        assert!(session
            .bindings
            .source_instances_in(&session.scopes, public)
            .is_empty());
    }

    #[test]
    fn independent_authored_domains_keep_late_group_original_support() {
        use super::super::prepared::tests::{authored_domain_fixture, authored_domain_owner};
        let targets = authored_domain_fixture();
        let d_owner = authored_domain_owner("SourceDomainD");
        let e_owner = authored_domain_owner("SourceDomainE");
        let root = tempfile::tempdir().unwrap();
        let recovery = crate::session::recovery_test_fixture::RecoveryFixture::create(root.path());
        let mut session = publication_session(&recovery, root.path(), 824);
        let public = session.mint_scope(ScopeId::ROOT).unwrap();
        let d = session.mint_detached_scope(public).unwrap();
        let e = session.mint_detached_scope(public).unwrap();
        let (target_d, keys_d, _placement_d) =
            super::super::prepared::tests::install_runtime_fixture_in(
                &mut session,
                d,
                targets,
                "dFirst",
            );
        let (target_e, keys_e, _placement_e) =
            super::super::prepared::tests::install_runtime_fixture_in(
                &mut session,
                e,
                targets,
                "eFirst",
            );
        let support = |session: &PersistentSession, scope| {
            selected_sources(session, scope)
                .into_iter()
                .find(|lease| {
                    lease.binder().binder.module == "SourceDomainSupport"
                        && lease.binder().binder.occurrence == "support"
                })
                .expect("the real producer must retain its exact support export")
        };
        let original_support = support(&session, d);
        let independent_support = support(&session, e);
        assert_ne!(original_support.instance(), independent_support.instance());
        assert_eq!(original_support.binding(), independent_support.binding());
        for (scope, keys, owner) in [(d, &keys_d, d_owner), (e, &keys_e, e_owner)] {
            mint_fixture_origin(&mut session, scope, owner.clone());
            let publication = session
                .bindings
                .prepare_authored_source_publication_in(
                    &session.scopes,
                    scope,
                    public,
                    &[],
                    &keys.selected_keys(),
                    &[owner],
                )
                .unwrap();
            session
                .bindings
                .reserve_promotion(&session.scopes, publication)
                .unwrap()
                .commit();
        }
        let later = session.mint_detached_scope(public).unwrap();
        let (target_late, _, _placement_late) =
            super::super::prepared::tests::install_runtime_fixture_in(
                &mut session,
                later,
                targets,
                "dLater",
            );
        let later_support = support(&session, later);
        assert_eq!(later_support.instance(), original_support.instance());
        assert_eq!(later_support.handle(), original_support.handle());
        assert_ne!(later_support.instance(), independent_support.instance());
        for target in [target_d, target_e, target_late] {
            assert!(session.prepared_mut().unwrap().unpin(target));
        }
        for scope in [d, e, later, public] {
            session.retire_scope(scope);
        }
        session
            .prepared_mut()
            .unwrap()
            .quiesce_and_collect_now()
            .unwrap();
        assert_eq!(session.persistent_roots_count(), 0);
        assert_eq!(session.residency().unwrap().programs, 0);
    }

    #[test]
    fn nested_authored_domains_keep_unmaterialized_capture_after_origin_retirement() {
        use super::super::prepared::tests::{
            authored_domain_fixture, authored_domain_owner, install_runtime_fixture_in,
        };
        let targets = authored_domain_fixture();
        let d_owner = authored_domain_owner("SourceDomainD");
        let e_owner = authored_domain_owner("SourceDomainE");
        for reversed in [false, true] {
            let root = tempfile::tempdir().unwrap();
            let recovery =
                crate::session::recovery_test_fixture::RecoveryFixture::create(root.path());
            let mut session = publication_session(&recovery, root.path(), 825);
            let public = session.mint_scope(ScopeId::ROOT).unwrap();
            let d = session.mint_detached_scope(public).unwrap();
            mint_fixture_origin(&mut session, d, d_owner.clone());
            let e = session.mint_detached_scope(d).unwrap();
            assert!(
                selected_sources(&session, e).is_empty(),
                "D is unmaterialized at capture"
            );
            mint_fixture_origin(&mut session, e, e_owner.clone());
            let (td, kd, _placement_d) =
                install_runtime_fixture_in(&mut session, d, targets, "dFirst");
            let (te, ke, _placement_e) =
                install_runtime_fixture_in(&mut session, e, targets, "eFirst");
            let support_a = selected_sources(&session, d)
                .into_iter()
                .find(|lease| lease.owner().module == "SourceDomainSupport")
                .unwrap();
            let support_b = selected_sources(&session, e)
                .into_iter()
                .find(|lease| lease.owner().module == "SourceDomainSupport")
                .unwrap();
            assert_ne!(support_a.instance(), support_b.instance());
            let publications = if reversed {
                vec![(e, &ke, &e_owner), (d, &kd, &d_owner)]
            } else {
                vec![(d, &kd, &d_owner), (e, &ke, &e_owner)]
            };
            for (scope, keys, owner) in publications {
                let prepared = session
                    .bindings
                    .prepare_authored_source_publication_in(
                        &session.scopes,
                        scope,
                        public,
                        &[],
                        &keys.selected_keys(),
                        &[owner.clone()],
                    )
                    .unwrap();
                session
                    .bindings
                    .reserve_promotion(&session.scopes, prepared)
                    .unwrap()
                    .commit();
            }
            for target in [td, te] {
                assert!(session.prepared_mut().unwrap().unpin(target));
            }
            session.retire_scope(d);
            session.retire_scope(e);
            let later = session.mint_detached_scope(public).unwrap();
            let (late_d, _, _placement_late_d) =
                install_runtime_fixture_in(&mut session, later, targets, "dLater");
            let (late_e, _, _placement_late_e) =
                install_runtime_fixture_in(&mut session, later, targets, "eLater");
            let selected = session
                .bindings
                .native_domain_selection_in(&session.scopes, later)
                .unwrap();
            let d_domain = selected
                .domain_for_owner(selected.current(), &d_owner)
                .unwrap();
            let e_domain = selected
                .domain_for_owner(selected.current(), &e_owner)
                .unwrap();
            assert_ne!(d_domain, e_domain);
            for (domain, expected) in [(d_domain, &support_a), (e_domain, &support_b)] {
                assert!(selected
                    .roots()
                    .iter()
                    .any(|(key, lease)| key.domain == domain
                        && lease.handle() == expected.handle()
                        && lease.instance() == expected.instance()));
            }
            let d2_leases: Vec<_> = selected_sources(&session, later)
                .into_iter()
                .filter(|lease| {
                    lease.owner().module == "SourceDomainD"
                        && lease.binder().binder.occurrence == "d2"
                })
                .collect();
            assert_eq!(d2_leases.len(), 2);
            assert_ne!(d2_leases[0].instance(), d2_leases[1].instance());
            assert_eq!(
                d2_leases[0].binding(),
                d2_leases[1].binding(),
                "same issued D2 product through distinct actual domains"
            );
            assert!(session.prepared_mut().unwrap().unpin(late_d));
            assert!(session.prepared_mut().unwrap().unpin(late_e));
            session.retire_scope(later);
            session.retire_scope(public);
            session
                .prepared_mut()
                .unwrap()
                .quiesce_and_collect_now()
                .unwrap();
            assert_eq!(session.persistent_roots_count(), 0);
            assert_eq!(session.residency().unwrap().programs, 0);
        }
    }

    #[test]
    fn certified_source_plan_ignores_unrelated_sibling_observation_changes() {
        use super::super::prepared::tests::compile_source_publication_fixture;
        let targets = compile_source_publication_fixture();
        let compiled =
            super::super::turn::CompiledTurn::from_runtime_target(targets, "result").unwrap();
        let code = compiled.code();
        let root = tempfile::tempdir().unwrap();
        let recovery = crate::session::recovery_test_fixture::RecoveryFixture::create(root.path());
        let mut session = publication_session(&recovery, root.path(), 828);
        let scope = session.mint_detached_scope(ScopeId::ROOT).unwrap();
        let plan = Arc::new(
            super::super::prepared::NativeInstantiationPlan::prepare_code(
                &code,
                &session.certified_image_registry(),
            )
            .unwrap(),
        );
        let _placement = session.prepared_lexical_scope_lease(scope).unwrap();
        let settled = session
            .with_source_compiler_transaction(
                targets.source.clone(),
                tidepool_toolchain::artifacts::CompileWorkload::Foreground,
                crate::CompilerTransactionCancellation::new(),
                None,
                |_| {},
                |mut session, _| {
                    let observation = super::super::prepared::tests::evaluated_publication_fixture(
                        &mut session,
                        "observation",
                        922,
                    );
                    let id = observation.id;
                    session.bind_in(scope, observation).unwrap();
                    let source_entry = session.bindings.get(id).unwrap();
                    let mut alias = tidepool_codegen::binding_table::BindingEntry {
                        name: source_entry.name.clone(),
                        id: source_entry.id,
                        module: source_entry.module,
                        value: source_entry.value.clone(),
                        type_display: source_entry.type_display.clone(),
                        defining_expr: None,
                        scope: source_entry.scope,
                    };
                    alias.id = SessionVarId::from_extract(9922);
                    alias.name = tidepool_repr::BindingName("sourceAlias".into());
                    alias.module = SessionModule::val(Generation(9922));
                    alias.value.identity.module = alias.module.module_name();
                    alias.value.identity.occurrence = alias.name.0.clone();
                    tidepool_testing::with_settlement(|settlement| {
                        session.publish_alias_in(scope, alias, id, settlement)
                    })
                    .unwrap();
                    let resolved = session
                        .resolve_closed_turn_in(
                            scope,
                            &super::super::prepared::ClosedInstantiationPlan::restrict(plan)
                                .unwrap(),
                            &super::super::resident::CapturedSourceOrigin::from_runtime_targets(
                                targets,
                            ),
                        )
                        .unwrap();
                    let admitted = session.public_visibility_snapshot_in(scope).unwrap();
                    let cache = session
                        .bindings()
                        .scope_witness(session.scope_tree(), scope)
                        .unwrap();
                    let sibling = session.mint_isolated_scope();
                    let _sibling_placement = session.prepared_lexical_scope_lease(sibling).unwrap();
                    let sibling_observation =
                        super::super::prepared::tests::evaluated_publication_fixture(
                            &mut session,
                            "sibling",
                            923,
                        );
                    let sibling_id = sibling_observation.id;
                    session.bind_in(sibling, sibling_observation).unwrap();
                    let source_entry = session.bindings.get(sibling_id).unwrap();
                    let mut alias = tidepool_codegen::binding_table::BindingEntry {
                        name: source_entry.name.clone(),
                        id: source_entry.id,
                        module: source_entry.module,
                        value: source_entry.value.clone(),
                        type_display: source_entry.type_display.clone(),
                        defining_expr: None,
                        scope: source_entry.scope,
                    };
                    alias.id = SessionVarId::from_extract(9923);
                    alias.name = tidepool_repr::BindingName("siblingAlias".into());
                    alias.module = SessionModule::val(Generation(9923));
                    alias.value.identity.module = alias.module.module_name();
                    alias.value.identity.occurrence = alias.name.0.clone();
                    tidepool_testing::with_settlement(|settlement| {
                        session.publish_alias_in(sibling, alias, sibling_id, settlement)
                    })
                    .unwrap();
                    assert_ne!(
                        session
                            .bindings()
                            .scope_witness(session.scope_tree(), scope)
                            .unwrap(),
                        cache
                    );
                    assert_eq!(
                        session.public_visibility_snapshot_in(scope).unwrap(),
                        admitted
                    );
                    let installed = session
                        .install_native_turn_in(scope, &targets.artifacts.table, resolved)
                        .unwrap();
                    assert_eq!(
                        installed.binding_snapshot.as_ref(),
                        &session
                            .bindings()
                            .scope_snapshot(session.scope_tree(), scope)
                            .unwrap(),
                        "actual native registration agrees with its projected owner proof",
                    );
                    let (program, _, _) = installed.into_parts();
                    assert!(session.prepared_mut().unwrap().unpin(program));
                },
            )
            .unwrap();
        let outcome = settled.into_outcome();
        assert!(matches!(
            outcome.close,
            crate::CompilerTransactionClose::NotStarted | crate::CompilerTransactionClose::Clean
        ));
    }

    #[test]
    fn source_domain_metadata_change_refuses_prepared_install_atomically() {
        use super::super::prepared::tests::compile_source_publication_fixture;
        let targets = compile_source_publication_fixture();
        let compiled =
            super::super::turn::CompiledTurn::from_runtime_target(targets, "result").unwrap();
        let code = compiled.code();
        let root = tempfile::tempdir().unwrap();
        let recovery = crate::session::recovery_test_fixture::RecoveryFixture::create(root.path());
        let mut session = publication_session(&recovery, root.path(), 826);
        let scope = session.mint_detached_scope(ScopeId::ROOT).unwrap();
        let plan = Arc::new(
            super::super::prepared::NativeInstantiationPlan::prepare_code(
                &code,
                &session.certified_image_registry(),
            )
            .unwrap(),
        );
        let _placement = session.prepared_lexical_scope_lease(scope).unwrap();
        let settled = session
            .with_source_compiler_transaction(
                targets.source.clone(),
                tidepool_toolchain::artifacts::CompileWorkload::Foreground,
                crate::CompilerTransactionCancellation::new(),
                None,
                |_| {},
                |mut session, _| {
                    let resolved = session
                        .resolve_closed_turn_in(
                            scope,
                            &super::super::prepared::ClosedInstantiationPlan::restrict(plan)
                                .unwrap(),
                            &super::super::resident::CapturedSourceOrigin::from_runtime_targets(
                                targets,
                            ),
                        )
                        .unwrap();
                    let mut metadata = targets.artifacts.table.clone();
                    let staged_only =
                        super::constructor_admission_tests::constructor(991337, "StagedOnly", 0);
                    metadata.insert_checked(staged_only.clone()).unwrap();
                    let before = session.public_visibility_snapshot_in(scope).unwrap();
                    let owner = code
                        .certification()
                        .unwrap()
                        .linked_target()
                        .unwrap()
                        .acquired()
                        .find_map(|acquired| acquired.home_code_owner().cloned())
                        .expect("actual producer selects a HOME group");
                    mint_fixture_origin(&mut session, scope, owner);
                    let after = session.public_visibility_snapshot_in(scope).unwrap();
                    assert_eq!(before.source_instances, after.source_instances);
                    assert_eq!(before.bindings, after.bindings);
                    assert_ne!(before.source_selection, after.source_selection);
                    assert!(matches!(
                        session.install_native_turn_in(scope, &metadata, resolved),
                        Err(PreparedRuntimeError::SourceScopeAdmission)
                    ));
                    assert!(session.residency().is_none());
                    assert!(session.session_table().get(staged_only.id).is_none());
                    assert_eq!(session.public_visibility_snapshot_in(scope).unwrap(), after);
                },
            )
            .unwrap();
        let outcome = settled.into_outcome();
        assert!(matches!(
            outcome.close,
            crate::CompilerTransactionClose::NotStarted | crate::CompilerTransactionClose::Clean
        ));
    }

    #[test]
    fn failed_late_sibling_attachment_restores_capture_custody_and_selection() {
        use super::super::prepared::tests::{
            compile_source_publication_fixture, install_runtime_fixture_in,
        };
        let targets = compile_source_publication_fixture();
        let root = tempfile::tempdir().unwrap();
        let recovery = crate::session::recovery_test_fixture::RecoveryFixture::create(root.path());
        let mut session = publication_session(&recovery, root.path(), 827);
        let a = session.mint_detached_scope(ScopeId::ROOT).unwrap();
        let (ta, _, _placement_a) = install_runtime_fixture_in(&mut session, a, targets, "first");
        let b = session.mint_detached_scope(a).unwrap();
        let (tb, _, _placement_a_second) =
            install_runtime_fixture_in(&mut session, a, targets, "second");
        let original_b = selected_sources(&session, a)
            .into_iter()
            .find(|lease| lease.binder().binder.occurrence == "second")
            .unwrap();
        let before_custody = session.bindings.source_instance_keys_in(&session.scopes, b);
        let before_selection = selected_sources(&session, b);
        let (failed, delta, _placement_b) =
            install_runtime_fixture_in(&mut session, b, targets, "second");
        assert_eq!(delta.selected_keys().len(), 1);
        assert!(selected_sources(&session, b)
            .iter()
            .any(|lease| lease.handle() == original_b.handle()));
        assert!(session.prepared_mut().unwrap().unpin(failed));
        assert!(session.retire_failed_turn_source_instances(b, &delta));
        assert!(
            !session.retire_failed_turn_source_instances(b, &delta),
            "admission delta rolls back once"
        );
        assert_eq!(
            session.bindings.source_instance_keys_in(&session.scopes, b),
            before_custody
        );
        assert_eq!(selected_sources(&session, b).len(), before_selection.len());
        assert!(selected_sources(&session, a)
            .iter()
            .any(|lease| lease.handle() == original_b.handle()));
        for target in [ta, tb] {
            session.prepared_mut().unwrap().unpin(target);
        }
        session.retire_scope(a);
        assert!(
            !session.prepared_mut().unwrap().release(original_b.handle()),
            "failed B admission does not retain A's b root"
        );
        assert_eq!(selected_sources(&session, b).len(), before_selection.len());
        session.retire_scope(b);
        session
            .prepared_mut()
            .unwrap()
            .quiesce_and_collect_now()
            .unwrap();
        assert_eq!(session.persistent_roots_count(), 0);
    }

    #[test]
    fn stale_sibling_descriptor_cannot_restore_released_root_with_live_anchor() {
        use super::super::prepared::tests::{
            compile_source_publication_fixture, install_runtime_fixture_in,
        };
        let targets = compile_source_publication_fixture();
        let mut session = PersistentSession::new(None, 1024 * 1024);
        let source = session.mint_isolated_scope_with_lease().unwrap();
        let a = source.scope();
        let (first, _, _first_placement) =
            install_runtime_fixture_in(&mut session, a, targets, "first");
        let b = session.mint_detached_scope(a).unwrap();
        let b_placement = session.prepared_lexical_scope_lease(b).unwrap();
        let before = session.bindings.source_instance_keys_in(&session.scopes, b);
        let (second, delta, _second_placement) =
            install_runtime_fixture_in(&mut session, a, targets, "second");
        let selected = session
            .bindings
            .native_domain_selection_in(&session.scopes, b)
            .unwrap();
        let anchor = selected
            .roots()
            .values()
            .find(|lease| lease.export().occurrence == "first")
            .expect("real recursive first export is held by capture");
        let stale = session
            .bindings
            .source_instances_in(&session.scopes, a)
            .into_iter()
            .find(|lease| lease.export().occurrence == "second")
            .expect("real sibling was installed");
        assert_eq!(
            stale.binding_key(),
            anchor.binding_key(),
            "actual recursive group premise"
        );
        assert_eq!(stale.instance(), anchor.instance());
        let compiled =
            super::super::turn::CompiledTurn::from_runtime_target(targets, "second").unwrap();
        let plan = super::super::prepared::ClosedInstantiationPlan::prepare(
            &compiled,
            &session.certified_image_registry(),
        )
        .unwrap();
        let origin = super::super::resident::CapturedSourceOrigin::from_runtime_targets(targets);
        let settled = session
            .with_source_compiler_transaction(
                targets.source.clone(),
                tidepool_toolchain::artifacts::CompileWorkload::Foreground,
                crate::CompilerTransactionCancellation::new(),
                None,
                |_| {},
                |session, _| {
                    session.admit_source_lease(source.clone()).unwrap();
                    session.admit_source_lease(b_placement.clone()).unwrap();
                    let resolved = session.resolve_closed_turn_in(b, &plan, &origin).unwrap();
                    let plan = resolved.instantiation.plan();
                    let admitted_metadata = session
                        .stage_install_metadata(
                            Some(compiled.table()),
                            plan.target_constructors(),
                            plan.dependency_constructors(),
                        )
                        .unwrap();
                    let staged = session
                        .machine
                        .as_mut()
                        .unwrap()
                        .install_native_turn(
                            &resolved.instantiation,
                            &resolved.sources,
                            &session.bindings,
                            &session.scopes,
                            b,
                        )
                        .unwrap();
                    assert!(
                        staged
                            .domain_leases()
                            .iter()
                            .any(|attachment| attachment.lease().handle() == stale.handle()),
                        "actual production stage retains the already-owned sibling descriptor"
                    );
                    assert!(session.prepared_mut().unwrap().unpin(second));
                    assert!(session.retire_failed_turn_source_instances(a, &delta));
                    assert!(!session.prepared_mut().unwrap().release(stale.handle()));
                    let revision = session.bindings.mutation_revision();
                    let snapshot = session.bindings.scope_snapshot(&session.scopes, b).unwrap();
                    let metadata = session.session_table().clone();
                    assert!(matches!(
                        session.finish_certified_turn_in(
                            b,
                            None,
                            staged,
                            admitted_metadata,
                            snapshot.clone()
                        ),
                        Err(PreparedRuntimeError::SourceScopeAdmission)
                    ));
                    assert_eq!(session.bindings.mutation_revision(), revision);
                    assert_eq!(
                        session.bindings.scope_snapshot(&session.scopes, b).unwrap(),
                        snapshot
                    );
                    assert_eq!(session.session_table(), &metadata);
                    assert_eq!(
                        session.bindings.source_instance_keys_in(&session.scopes, b),
                        before
                    );
                    assert!(
                        !session
                            .bindings
                            .source_instances_in(&session.scopes, a)
                            .iter()
                            .any(|lease| lease.handle() == stale.handle()),
                        "released descriptor is absent from actual source custody"
                    );
                    let (fresh, _, placement) =
                        install_runtime_fixture_in(session, b, targets, "second");
                    Ok::<_, PreparedRuntimeError>((fresh, placement))
                },
            )
            .unwrap();
        let outcome = settled.into_outcome();
        assert!(matches!(
            outcome.close,
            crate::CompilerTransactionClose::Clean | crate::CompilerTransactionClose::NotStarted
        ));
        let (fresh, _fresh_placement) = outcome.action.unwrap();
        let live = session
            .bindings
            .source_instances_in(&session.scopes, b)
            .into_iter()
            .find(|lease| lease.export().occurrence == "second")
            .unwrap();
        assert_eq!(
            live.instance(),
            stale.instance(),
            "exact existing group instance remains anchored"
        );
        assert_ne!(
            live.handle(),
            stale.handle(),
            "only a newly issued physical root is admitted"
        );
        for target in [first, fresh] {
            assert!(session.prepared_mut().unwrap().unpin(target));
        }
        session.retire_scope(a);
        session.retire_scope(b);
        session
            .prepared_mut()
            .unwrap()
            .quiesce_and_collect_now()
            .unwrap();
        assert_eq!(session.persistent_roots_count(), 0);
        assert_eq!(session.residency().unwrap().programs, 0);
    }

    #[test]
    fn disjoint_binding_publications_commit_once_without_erasing_the_other_actor() {
        let dir = tempfile::tempdir().unwrap();
        let recovery = crate::session::recovery_test_fixture::RecoveryFixture::create(dir.path());
        let mut session = publication_session(&recovery, dir.path(), 72);
        let public_a = session.mint_scope(ScopeId::ROOT).unwrap();
        let public_b = session.mint_scope(ScopeId::ROOT).unwrap();
        let private_a = session.mint_detached_scope(public_a).unwrap();
        let private_b = session.mint_detached_scope(public_b).unwrap();
        let actor_a = public_owner("root/a");
        let actor_b = public_owner("root/b");
        session
            .bind_durable_public_scope(actor_a.clone(), public_a)
            .unwrap();
        session
            .bind_durable_public_scope(actor_b.clone(), public_b)
            .unwrap();
        let base_a = session
            .snapshot_binding_publication(actor_a.clone(), public_a, private_a, vec![])
            .unwrap();
        let cancelled = base_a.clone().stage().unwrap();
        let refused = base_a.clone().stage().unwrap();
        let staged_a = base_a.stage().unwrap();
        let staged_b = session
            .snapshot_binding_publication(actor_b.clone(), public_b, private_b, vec![])
            .unwrap()
            .stage()
            .unwrap();
        assert!(matches!(
            session
                .attempt_public_manifest(staged_b, &PublicationDecision::new())
                .map(crate::session::settled_manifest_attempt)
                .unwrap(),
            PublicManifestCommit::Durable
        ));
        assert_eq!(
            session
                .public_visibility_snapshot_in(public_b)
                .unwrap()
                .epoch,
            1
        );
        assert_eq!(
            session
                .public_visibility_snapshot_in(public_a)
                .unwrap()
                .epoch,
            0
        );
        let after_b = crate::session::recovery_test_fixture::domain_state(session.lib());
        let cancellation = PublicationDecision::new();
        cancellation.request_cancellation();
        assert!(matches!(
            session
                .attempt_public_manifest(cancelled, &cancellation)
                .unwrap(),
            crate::session::PublicationAttempt::Settled(PublicManifestCommit::Cancelled)
        ));
        recovery
            .store
            .inject_fault(crate::session::recovery_store::StoreFault::BeforeCommit);
        let failure = PublicationDecision::new();
        assert!(matches!(
            session.attempt_public_manifest(refused, &failure).unwrap(),
            crate::session::PublicationAttempt::Settled(PublicManifestCommit::Refused { .. })
        ));
        assert_eq!(failure.phase(), super::super::PublicationPhase::Terminated);
        assert_eq!(
            crate::session::recovery_test_fixture::domain_state(session.lib()),
            after_b
        );
        let graph = crate::session::recovery_test_fixture::graph(session.lib());
        assert!(graph.surface(&actor_a).unwrap().is_none());
        assert_eq!(graph.surface(&actor_b).unwrap().unwrap().epoch, 1);
        let a_decision = PublicationDecision::new();
        assert!(matches!(
            session
                .attempt_public_manifest(staged_a, &a_decision)
                .unwrap(),
            crate::session::PublicationAttempt::Settled(PublicManifestCommit::Durable)
        ));
        assert_eq!(
            a_decision.phase(),
            super::super::PublicationPhase::Published
        );
        assert_eq!(
            session
                .public_visibility_snapshot_in(public_a)
                .unwrap()
                .epoch,
            1
        );
        let restored = crate::session::recovery_test_fixture::graph(session.lib());
        assert_eq!(restored.public_surfaces().count(), 2);
        assert_eq!(
            restored
                .public_surfaces()
                .filter(|surface| surface.owner == actor_a)
                .count(),
            1
        );
        assert_eq!(
            restored
                .public_surfaces()
                .filter(|surface| surface.owner == actor_b)
                .count(),
            1
        );
    }

    #[test]
    fn private_revision_invalidates_stage_before_cancellation_claim() {
        let dir = tempfile::tempdir().unwrap();
        let recovery = crate::session::recovery_test_fixture::RecoveryFixture::create(dir.path());
        let mut session = publication_session(&recovery, dir.path(), 72);
        let public = ScopeId::ROOT;
        let private = session.mint_detached_scope(public).unwrap();
        let owner = public_owner("root");
        session
            .bind_durable_public_scope(owner.clone(), public)
            .unwrap();
        let public_base = session.public_visibility_snapshot_in(public).unwrap();
        let stage = session
            .snapshot_binding_publication(owner.clone(), public, private, vec![])
            .unwrap()
            .stage()
            .unwrap();
        // Native instance-only progress may leave the declaration tip and
        // materialized names unchanged. Its owning revision still fences it.
        session.advance_public_visibility(private);
        assert_eq!(
            session.public_visibility_snapshot_in(public).unwrap(),
            public_base
        );
        let decision = PublicationDecision::new();
        assert!(matches!(
            session.attempt_public_manifest(stage, &decision).unwrap(),
            crate::session::PublicationAttempt::Settled(PublicManifestCommit::Refused { .. })
        ));
        assert_eq!(decision.phase(), super::super::PublicationPhase::Running);
        assert!(!crate::session::recovery_test_fixture::has_public_owners(
            session.lib()
        ));
        let retry = session
            .snapshot_binding_publication(owner, public, private, vec![])
            .unwrap()
            .stage()
            .unwrap();
        decision.request_cancellation();
        assert!(matches!(
            session
                .attempt_public_manifest(retry, &decision)
                .map(crate::session::settled_manifest_attempt)
                .unwrap(),
            PublicManifestCommit::Cancelled
        ));
        assert_eq!(
            session.public_visibility_snapshot_in(public).unwrap(),
            public_base
        );
        assert!(!crate::session::recovery_test_fixture::has_public_owners(
            session.lib()
        ));
    }

    #[test]
    fn public_revision_invalidates_stage_and_retry_advances_once() {
        let dir = tempfile::tempdir().unwrap();
        let recovery = crate::session::recovery_test_fixture::RecoveryFixture::create(dir.path());
        let mut session = publication_session(&recovery, dir.path(), 72);
        let public = ScopeId::ROOT;
        let private = session.mint_detached_scope(public).unwrap();
        let owner = public_owner("root");
        session
            .bind_durable_public_scope(owner.clone(), public)
            .unwrap();
        let stage = session
            .snapshot_binding_publication(owner.clone(), public, private, vec![])
            .unwrap()
            .stage()
            .unwrap();
        session.advance_public_visibility(public);
        let decision = PublicationDecision::new();
        assert!(matches!(
            session.attempt_public_manifest(stage, &decision).unwrap(),
            crate::session::PublicationAttempt::RestageMetadata(_)
        ));
        assert_eq!(decision.phase(), super::super::PublicationPhase::Running);
        let retry = session
            .snapshot_binding_publication(owner, public, private, vec![])
            .unwrap()
            .stage()
            .unwrap();
        assert!(matches!(
            session
                .attempt_public_manifest(retry, &decision)
                .map(crate::session::settled_manifest_attempt)
                .unwrap(),
            PublicManifestCommit::Durable
        ));
        assert_eq!(decision.phase(), super::super::PublicationPhase::Published);
        assert_eq!(
            session.public_visibility_snapshot_in(public).unwrap().epoch,
            2
        );
    }

    #[test]
    fn exhausted_public_revision_refuses_before_manifest_and_claim() {
        let dir = tempfile::tempdir().unwrap();
        let recovery = crate::session::recovery_test_fixture::RecoveryFixture::create(dir.path());
        let mut session = publication_session(&recovery, dir.path(), 72);
        let public = ScopeId::ROOT;
        let private = session.mint_detached_scope(public).unwrap();
        let owner = public_owner("root");
        session
            .bind_durable_public_scope(owner.clone(), public)
            .unwrap();
        session.public_visibility_epochs.insert(public, u64::MAX);
        let stage = session
            .snapshot_binding_publication(owner, public, private, vec![])
            .unwrap()
            .stage()
            .unwrap();
        let decision = PublicationDecision::new();
        assert!(matches!(
            session
                .attempt_public_manifest(stage, &decision)
                .map(crate::session::settled_manifest_attempt),
            Err(SessionError::RecoveryManifest { .. })
        ));
        assert_eq!(decision.phase(), super::super::PublicationPhase::Running);
        assert!(!crate::session::recovery_test_fixture::has_public_owners(
            session.lib()
        ));
    }

    #[test]
    fn staged_binding_refuses_replaced_database_before_claim() {
        let dir = tempfile::tempdir().unwrap();
        let recovery = crate::session::recovery_test_fixture::RecoveryFixture::create(dir.path());
        let mut session = publication_session(&recovery, dir.path(), 72);
        let private = session.mint_detached_scope(ScopeId::ROOT).unwrap();
        let owner = public_owner("root");
        session
            .bind_durable_public_scope(owner.clone(), ScopeId::ROOT)
            .unwrap();
        let staged = session
            .snapshot_binding_publication(owner, ScopeId::ROOT, private, vec![])
            .unwrap()
            .stage()
            .unwrap();
        let path = recovery.store.path();
        std::fs::rename(path, path.with_extension("original")).unwrap();
        let _replacement = crate::session::RunRecoveryStore::create(path).unwrap();
        let decision = PublicationDecision::new();
        assert!(matches!(
            session.attempt_public_manifest(staged, &decision),
            Err(SessionError::RecoveryStore(error)) if error.kind == crate::session::StoreErrorKind::Integrity
        ));
        assert_eq!(decision.phase(), super::super::PublicationPhase::Running);
        assert_eq!(
            session
                .public_visibility_snapshot_in(ScopeId::ROOT)
                .unwrap()
                .epoch,
            0
        );
    }

    #[test]
    fn staged_binding_refuses_drift_from_installed_graph_before_claim() {
        let dir = tempfile::tempdir().unwrap();
        let recovery = crate::session::recovery_test_fixture::RecoveryFixture::create(dir.path());
        let mut session = publication_session(&recovery, dir.path(), 72);
        let public = ScopeId::ROOT;
        let private = session.mint_detached_scope(public).unwrap();
        let owner = public_owner("root");
        session
            .bind_durable_public_scope(owner.clone(), public)
            .unwrap();
        let capture = |session: &PersistentSession| {
            session
                .snapshot_binding_publication(owner.clone(), public, private, vec![])
                .unwrap()
                .stage()
                .unwrap()
        };
        let version = crate::session::recovery_test_fixture::domain_state(session.lib()).revision;
        let older = capture(&session);
        session
            .lib_mut()
            .reserve_declaration_generation_durable()
            .unwrap();
        assert_ne!(
            crate::session::recovery_test_fixture::domain_state(session.lib()).revision,
            version
        );
        let latest = capture(&session);
        let before = session.public_visibility_snapshot_in(public).unwrap();
        // A separate writer advances storage without advancing this
        // session's installed graph. Restaging locally would reuse it.
        let domain = RecoveryDomainId::Session(tidepool_repr::SessionId(72));
        let store = &recovery.store;
        let current = store.read_domain(domain).unwrap().unwrap();
        let StoreDisposition::Committed(refill) = store.reserve_ceiling(
            domain,
            current.revision,
            Generation(current.allocation_ceiling.0 + 1),
        ) else {
            panic!("durable reservation failed")
        };
        for staged in [latest, older] {
            let decision = PublicationDecision::new();
            assert!(matches!(
                session.attempt_public_manifest(staged, &decision),
                Err(SessionError::RecoveryStoreRefused(
                    crate::session::StoreRefusal::StaleRevision
                ))
            ));
            assert_eq!(decision.phase(), super::super::PublicationPhase::Running);
        }
        assert_eq!(
            session.public_visibility_snapshot_in(public).unwrap(),
            before
        );
        assert_eq!(
            store.read_domain(domain).unwrap().unwrap().revision,
            refill.revision
        );
        assert!(!crate::session::recovery_test_fixture::has_public_owners(
            session.lib()
        ));
    }

    #[test]
    fn staged_publication_refuses_retired_scope_and_foreign_session() {
        let dir = tempfile::tempdir().unwrap();
        let recovery = crate::session::recovery_test_fixture::RecoveryFixture::create(dir.path());
        let mut first = publication_session(&recovery, dir.path(), 72);
        let mut second = publication_session(&recovery, dir.path(), 73);
        let public = first.mint_scope(ScopeId::ROOT).unwrap();
        let private = first.mint_detached_scope(public).unwrap();
        let owner = public_owner("root/a");
        first
            .bind_durable_public_scope(owner.clone(), public)
            .unwrap();
        second
            .bind_durable_public_scope(owner.clone(), ScopeId::ROOT)
            .unwrap();
        let foreign = first
            .snapshot_binding_publication(owner.clone(), public, private, vec![])
            .unwrap()
            .stage()
            .unwrap();
        assert!(matches!(
            second
                .attempt_public_manifest(foreign, &PublicationDecision::new())
                .unwrap(),
            crate::session::PublicationAttempt::Settled(PublicManifestCommit::Refused { .. })
        ));
        let retired = first
            .snapshot_binding_publication(owner, public, private, vec![])
            .unwrap()
            .stage()
            .unwrap();
        let metadata = first
            .snapshot_binding_publication(public_owner("root/a"), public, private, vec![])
            .unwrap()
            .stage()
            .unwrap();
        first
            .lib_mut()
            .reserve_declaration_generations_durable(65)
            .unwrap();
        let crate::session::PublicationAttempt::RestageMetadata(certified) = first
            .attempt_public_manifest(metadata, &PublicationDecision::new())
            .unwrap()
        else {
            panic!("allocation refill requires metadata refresh")
        };
        first.retire_scope(public);
        assert!(matches!(
            first.restage_publication_metadata(certified).unwrap(),
            crate::session::PublicationAttempt::Settled(PublicManifestCommit::Refused { .. })
        ));
        let decision = PublicationDecision::new();
        assert!(matches!(
            first.attempt_public_manifest(retired, &decision).unwrap(),
            crate::session::PublicationAttempt::Settled(PublicManifestCommit::Refused { .. })
        ));
        assert_eq!(decision.phase(), super::super::PublicationPhase::Running);
        assert!(!crate::session::recovery_test_fixture::has_public_owners(
            first.lib()
        ));
    }

    #[test]
    fn staged_publication_refuses_foreign_owner_and_accepts_in_range_reservation() {
        let dir = tempfile::tempdir().unwrap();
        let recovery = crate::session::recovery_test_fixture::RecoveryFixture::create(dir.path());
        let mut session = publication_session(&recovery, dir.path(), 72);
        let public_a = session.mint_scope(ScopeId::ROOT).unwrap();
        let public_b = session.mint_scope(ScopeId::ROOT).unwrap();
        let private_a = session.mint_detached_scope(public_a).unwrap();
        let actor_a = public_owner("root/a");
        let actor_b = public_owner("root/b");
        session
            .bind_durable_public_scope(actor_a.clone(), public_a)
            .unwrap();
        session
            .bind_durable_public_scope(actor_b.clone(), public_b)
            .unwrap();
        let mut foreign = session
            .snapshot_binding_publication(actor_a.clone(), public_a, private_a, vec![])
            .unwrap()
            .stage()
            .unwrap();
        let super::super::StagedPublication::Bindings { base, .. } = &mut foreign.0 else {
            unreachable!()
        };
        let super::super::PublicPublicationBaseline::Durable(base) = &mut base.target else {
            unreachable!()
        };
        base.owner = actor_b;
        assert!(matches!(
            session
                .attempt_public_manifest(foreign, &PublicationDecision::new())
                .map(crate::session::settled_manifest_attempt),
            Err(SessionError::WrongPublicManifestTicket)
        ));

        // Materialize the initial lease before capturing this in-range control.
        session.lib_mut().reserve_join_generation_durable().unwrap();
        let stage = session
            .snapshot_binding_publication(actor_a, public_a, private_a, vec![])
            .unwrap()
            .stage()
            .unwrap();
        let revision = session.lib().log.publication_revision();
        session.lib_mut().reserve_join_generation_durable().unwrap();
        assert_eq!(session.lib().log.publication_revision(), revision);
        let decision = PublicationDecision::new();
        assert!(matches!(
            session.attempt_public_manifest(stage, &decision).unwrap(),
            crate::session::PublicationAttempt::Settled(PublicManifestCommit::Durable)
        ));
        assert_eq!(decision.phase(), super::super::PublicationPhase::Published);
    }

    #[test]
    fn cancellation_and_transaction_refusal_do_not_publish() {
        let cancelled_dir = tempfile::tempdir().unwrap();
        let cancelled_recovery =
            crate::session::recovery_test_fixture::RecoveryFixture::create(cancelled_dir.path());
        let mut cancelled = publication_session(&cancelled_recovery, cancelled_dir.path(), 72);
        let private = cancelled.mint_detached_scope(ScopeId::ROOT).unwrap();
        let owner = public_owner("root");
        cancelled
            .bind_durable_public_scope(owner.clone(), ScopeId::ROOT)
            .unwrap();
        let stage = cancelled
            .snapshot_binding_publication(owner.clone(), ScopeId::ROOT, private, vec![])
            .unwrap()
            .stage()
            .unwrap();
        let decision = PublicationDecision::new();
        decision.request_cancellation();
        assert!(matches!(
            cancelled
                .attempt_public_manifest(stage, &decision)
                .map(crate::session::settled_manifest_attempt)
                .unwrap(),
            PublicManifestCommit::Cancelled
        ));
        assert!(!crate::session::recovery_test_fixture::has_public_owners(
            cancelled.lib()
        ));

        let failed_dir = tempfile::tempdir().unwrap();
        let failed_recovery =
            crate::session::recovery_test_fixture::RecoveryFixture::create(failed_dir.path());
        let mut failed = publication_session(&failed_recovery, failed_dir.path(), 73);
        let private = failed.mint_detached_scope(ScopeId::ROOT).unwrap();
        failed
            .bind_durable_public_scope(owner.clone(), ScopeId::ROOT)
            .unwrap();
        let stage = failed
            .snapshot_binding_publication(owner, ScopeId::ROOT, private, vec![])
            .unwrap()
            .stage()
            .unwrap();
        failed_recovery
            .store
            .inject_fault(crate::session::recovery_store::StoreFault::BeforeCommit);
        let decision = PublicationDecision::new();
        assert!(matches!(
            failed
                .attempt_public_manifest(stage, &decision)
                .map(crate::session::settled_manifest_attempt)
                .unwrap(),
            PublicManifestCommit::Refused { .. }
        ));
        assert_eq!(decision.phase(), super::super::PublicationPhase::Terminated);
        assert!(failed
            .lib()
            .durable_graph
            .as_ref()
            .unwrap()
            .graph
            .public_surfaces()
            .next()
            .is_none());
    }

    #[test]
    fn uncertain_terminal_publication_keeps_claim_and_cancellation_pending() {
        use crate::session::recovery_store::{RecoveryDomainId, StoreFault};

        let root = tempfile::tempdir().unwrap();
        let recovery = crate::session::recovery_test_fixture::RecoveryFixture::create(root.path());
        let owner_authority = Arc::clone(&recovery.owner);
        let mut session = publication_session(&recovery, root.path(), 74);
        let private = session.mint_detached_scope(ScopeId::ROOT).unwrap();
        let owner = public_owner("root/uncertain");
        session
            .bind_durable_public_scope(owner.clone(), ScopeId::ROOT)
            .unwrap();
        let staged = session
            .snapshot_binding_publication(owner.clone(), ScopeId::ROOT, private, vec![])
            .unwrap()
            .stage()
            .unwrap();
        recovery.store.inject_fault(StoreFault::CommitError);

        let decision = PublicationDecision::new();
        assert!(matches!(
            session
                .attempt_public_manifest_admitted(staged, || {
                    let claim = decision.claim_commit()?;
                    assert_eq!(
                        decision.request_cancellation(),
                        super::super::PublicationCancellation::PendingCommitOutcome
                    );
                    Some(claim)
                })
                .map(crate::session::settled_manifest_attempt)
                .unwrap(),
            PublicManifestCommit::RecoveryRequired { .. }
        ));
        assert_eq!(
            decision.phase(),
            super::super::PublicationPhase::CommitClaimed {
                cancellation_pending: true
            }
        );
        assert_eq!(
            decision.request_cancellation(),
            super::super::PublicationCancellation::PendingCommitOutcome
        );
        assert!(decision.claim_commit().is_none());
        assert!(recovery.store.ensure_ready().is_err());
        assert!(session
            .begin_durable_private_execution(&owner, ScopeId::ROOT)
            .is_err());
        assert!(session
            .lib()
            .durable_graph
            .as_ref()
            .unwrap()
            .graph
            .public_surfaces()
            .next()
            .is_none());

        drop(session);
        drop(recovery);
        let reopened =
            crate::session::recovery_test_fixture::RecoveryFixture::reopen(owner_authority);
        let domain = RecoveryDomainId::Session(tidepool_repr::SessionId(74));
        assert!(reopened
            .store
            .read_public_owner(domain, &owner)
            .unwrap()
            .is_some());
    }

    #[test]
    fn durable_public_owners_require_live_minted_scopes() {
        let dir = tempfile::tempdir().unwrap();
        let mut lib = SessionLib::open(
            tidepool_repr::SessionId(72),
            dir.path().join("session"),
            super::super::ModuleEnv::standalone_default(),
        )
        .unwrap();
        let recovery = crate::session::recovery_test_fixture::RecoveryFixture::create(dir.path());
        tidepool_testing::with_settlement(|settlement| recovery.attach_root(&mut lib, settlement))
            .unwrap();
        let mut session = PersistentSession::new(Some(lib), 1024);
        let first = session.mint_scope(ScopeId::ROOT).unwrap();
        let second = session.mint_scope(ScopeId::ROOT).unwrap();
        let actor = |path: &str| {
            RecoveryPublicOwner::new(&tidepool_repr::ActorPath::parse(path).unwrap(), 1).unwrap()
        };
        session
            .bind_durable_public_scope(actor("root/first"), first)
            .unwrap();
        session
            .bind_durable_public_scope(actor("root/second"), second)
            .unwrap();
        let unknown = ScopeId(u64::MAX);
        assert!(matches!(
            session.bind_durable_public_scope(actor("root/unknown"), unknown),
            Err(SessionError::DeadScope(scope)) if scope == unknown
        ));
        session.retire_scope(first);
        assert!(matches!(
            session.bind_durable_public_scope(actor("root/replacement"), first),
            Err(SessionError::DeadScope(scope)) if scope == first
        ));
        assert!(session
            .bind_durable_public_scope(actor("root/second"), first)
            .is_err());
        assert!(session
            .bind_durable_public_scope(actor("root/first"), second)
            .is_err());
    }

    #[test]
    fn detached_capture_survives_issuer_retirement_and_can_seed_later_child() {
        let mut session = PersistentSession::new(None, 1024);
        let issuer = session.mint_isolated_scope();
        let capture = session.mint_detached_scope(issuer).unwrap();
        assert_eq!(session.scope_tree().parent_of(capture), None);
        session.retire_scope(issuer);
        assert!(session.scope_tree().is_live(capture));
        let deferred = session.mint_detached_scope(capture).unwrap();
        assert_eq!(session.scope_tree().parent_of(deferred), None);
        session.retire_scope(capture);
        assert!(session.scope_tree().is_live(deferred));
        session.retire_scope(deferred);
    }
    use crate::session::{DurablePublicOwnerPublication, RecoveryDomainId, StoreDisposition};

    fn generation_refs(marker: u8) -> super::super::DurableGenerationReferences {
        use super::super::{
            ComposedPromptSnapshot, DurableGenerationReferences, GenerationArtifactReference,
        };
        DurableGenerationReferences {
            source: GenerationArtifactReference::capture(vec![marker, 1]),
            installation: GenerationArtifactReference::capture(vec![marker, 2]),
            prompts: ComposedPromptSnapshot::capture(format!("instructions {marker}")),
        }
    }
    #[test]
    fn generation_replacement_retains_a_readiness_and_scope_without_machine_epoch_change() {
        let root = tempfile::tempdir().unwrap();
        let (mut session, source, owner) = bootstrap_session(root.path(), 960);
        let a = source.scope();
        let ready_a = session.durable_public_readiness(&owner, a).unwrap();
        let decision = PublicationDecision::new();
        let initial = session
            .prepare_notebook_generation(a, &owner, None, generation_refs(1), None)
            .unwrap();
        assert!(matches!(
            session
                .commit_notebook_generation_continuing(initial, &decision, |_| {})
                .unwrap(),
            DurablePublicOwnerPublication::CommittedContinuing {
                cancellation_pending: false,
                ..
            }
        ));
        assert_eq!(decision.phase(), crate::session::PublicationPhase::Running);
        let store = session.lib().durable_graph.as_ref().unwrap().store.clone();
        let head_a = store
            .active_notebook_generation(RecoveryDomainId::Root, &owner)
            .unwrap()
            .unwrap();
        let b = session.mint_isolated_scope();
        let prepared = session
            .prepare_notebook_generation(b, &owner, Some(head_a.clone()), generation_refs(2), None)
            .unwrap();
        let owner_b = prepared.owner().clone();
        // Allocation metadata is a benign intervening write. The prepared
        // immutable generation must rebase without rerunning its installer.
        let state = store.read_domain(RecoveryDomainId::Root).unwrap().unwrap();
        assert!(matches!(
            store.reserve_ceiling(
                RecoveryDomainId::Root,
                state.revision,
                Generation(state.allocation_ceiling.0 + 1)
            ),
            StoreDisposition::Committed(_)
        ));
        let mut visible = false;
        let result = session
            .commit_notebook_generation_continuing(prepared, &decision, |readiness| {
                visible = true;
                assert_eq!(readiness.durable_owner(), &owner_b);
                assert!(readiness.is_current());
                assert!(ready_a.is_current());
            })
            .unwrap();
        assert!(visible);
        assert!(matches!(
            result,
            DurablePublicOwnerPublication::CommittedContinuing {
                cancellation_pending: false,
                ..
            }
        ));
        assert_eq!(decision.phase(), crate::session::PublicationPhase::Running);
        assert!(ready_a.is_ready());
        session.validate_lexical_scope_lease(a, &source).unwrap();
        assert_durable_execution(&mut session, &owner, &source);
        assert!(session.lib().current_exact_context_in(b).is_none());

        let head_b = store
            .active_notebook_generation(RecoveryDomainId::Root, &owner)
            .unwrap()
            .unwrap();
        let c = session.mint_isolated_scope();
        let prepared_c = session
            .prepare_notebook_generation(c, &owner, Some(head_b), generation_refs(3), None)
            .unwrap();
        let owner_c = prepared_c.owner().clone();
        assert!(matches!(
            session
                .commit_notebook_generation(prepared_c, &decision, |_| {})
                .unwrap(),
            DurablePublicOwnerPublication::Committed(_)
        ));
        assert_eq!(
            decision.phase(),
            crate::session::PublicationPhase::Published
        );
        assert_eq!(
            store
                .active_notebook_generation(RecoveryDomainId::Root, &owner)
                .unwrap()
                .unwrap()
                .owner,
            owner_c
        );
        assert!(store
            .read_public_owner(RecoveryDomainId::Root, &owner)
            .unwrap()
            .is_some());
    }

    #[test]
    fn generation_cancel_and_scope_mutation_do_not_publish_prepared_b() {
        let root = tempfile::tempdir().unwrap();
        let (mut session, source, owner) = bootstrap_session(root.path(), 961);
        let a = source.scope();
        let prepared = session
            .prepare_notebook_generation(a, &owner, None, generation_refs(1), None)
            .unwrap();
        session
            .commit_notebook_generation(prepared, &PublicationDecision::new(), |_| {})
            .unwrap();
        let store = session.lib().durable_graph.as_ref().unwrap().store.clone();
        let head = store
            .active_notebook_generation(RecoveryDomainId::Root, &owner)
            .unwrap()
            .unwrap();
        let inherited = session.mint_scope(a).unwrap();
        assert!(session
            .prepare_notebook_generation(
                inherited,
                &owner,
                Some(head.clone()),
                generation_refs(2),
                None
            )
            .is_err());
        let b = session.mint_isolated_scope();
        let prepared = session
            .prepare_notebook_generation(b, &owner, Some(head.clone()), generation_refs(2), None)
            .unwrap();
        let decision = PublicationDecision::new();
        decision.request_cancellation();
        assert!(matches!(
            session
                .commit_notebook_generation(prepared, &decision, |_| panic!(
                    "cancelled generation became visible"
                ))
                .unwrap(),
            DurablePublicOwnerPublication::Refused { .. }
        ));
        assert_eq!(
            store
                .active_notebook_generation(RecoveryDomainId::Root, &owner)
                .unwrap(),
            Some(head.clone())
        );
        let prepared = session
            .prepare_notebook_generation(b, &owner, Some(head.clone()), generation_refs(2), None)
            .unwrap();
        let current_b = session.adopt_initial_notebook_scope(b).unwrap();
        source_action(&mut session, &current_b, |session| {
            let value =
                super::super::prepared::tests::rooted_publication_fixture(session, "intruder", 963);
            session.bind_in(b, value).unwrap();
        });
        assert!(session
            .commit_notebook_generation(prepared, &PublicationDecision::new(), |_| panic!(
                "mutated scope published"
            ))
            .is_err());
        assert_eq!(
            store
                .active_notebook_generation(RecoveryDomainId::Root, &owner)
                .unwrap(),
            Some(head)
        );
    }

    #[test]
    fn generation_commit_refusal_terminates_but_uncertainty_keeps_the_claim_fenced() {
        use crate::session::recovery_store::StoreFault;

        let root = tempfile::tempdir().unwrap();
        let (mut session, source, owner) = bootstrap_session(root.path(), 966);
        let a = source.scope();
        let initial = session
            .prepare_notebook_generation(a, &owner, None, generation_refs(1), None)
            .unwrap();
        session
            .commit_notebook_generation(initial, &PublicationDecision::new(), |_| {})
            .unwrap();
        let head_a = session.active_notebook_generation(&owner).unwrap().unwrap();
        let store = session.lib().durable_graph.as_ref().unwrap().store.clone();
        let b = session.mint_isolated_scope();
        let refused = session
            .prepare_notebook_generation(b, &owner, Some(head_a.clone()), generation_refs(2), None)
            .unwrap();
        store.inject_fault(StoreFault::BeforeCommit);
        let refused_decision = PublicationDecision::new();
        assert!(matches!(
            session
                .commit_notebook_generation_continuing(refused, &refused_decision, |_| {})
                .unwrap(),
            DurablePublicOwnerPublication::Refused { .. }
        ));
        assert_eq!(
            refused_decision.phase(),
            crate::session::PublicationPhase::Terminated
        );
        assert_eq!(
            session.active_notebook_generation(&owner).unwrap(),
            Some(head_a.clone())
        );

        let uncertain = session
            .prepare_notebook_generation(b, &owner, Some(head_a), generation_refs(3), None)
            .unwrap();
        store.inject_fault(StoreFault::CommitError);
        let uncertain_decision = PublicationDecision::new();
        assert!(matches!(
            session
                .commit_notebook_generation_continuing(uncertain, &uncertain_decision, |_| {})
                .unwrap(),
            DurablePublicOwnerPublication::RecoveryRequired { .. }
        ));
        assert_eq!(
            uncertain_decision.phase(),
            crate::session::PublicationPhase::CommitClaimed {
                cancellation_pending: false
            }
        );
        assert!(uncertain_decision.claim_commit().is_none());
    }

    #[test]
    fn cancellation_during_confirmed_generation_commit_is_returned_to_the_actor() {
        let root = tempfile::tempdir().unwrap();
        let (mut session, source, owner) = bootstrap_session(root.path(), 965);
        let a = source.scope();
        let initial = session
            .prepare_notebook_generation(a, &owner, None, generation_refs(1), None)
            .unwrap();
        session
            .commit_notebook_generation(initial, &PublicationDecision::new(), |_| {})
            .unwrap();
        let head_a = session.active_notebook_generation(&owner).unwrap().unwrap();
        let b = session.mint_isolated_scope();
        let prepared_b = session
            .prepare_notebook_generation(b, &owner, Some(head_a), generation_refs(2), None)
            .unwrap();
        let decision = PublicationDecision::new();
        let mut cancel_result = None;
        let result = session
            .commit_notebook_generation_continuing(prepared_b, &decision, |_| {
                cancel_result = Some(decision.request_cancellation());
            })
            .unwrap();
        assert_eq!(
            cancel_result,
            Some(crate::session::PublicationCancellation::PendingCommitOutcome)
        );
        assert!(matches!(
            result,
            DurablePublicOwnerPublication::CommittedContinuing {
                cancellation_pending: true,
                ..
            }
        ));
        assert_eq!(
            decision.phase(),
            crate::session::PublicationPhase::CancellationRequested
        );

        let head_b = session.active_notebook_generation(&owner).unwrap().unwrap();
        let c = session.mint_isolated_scope();
        let prepared_c = session
            .prepare_notebook_generation(c, &owner, Some(head_b), generation_refs(3), None)
            .unwrap();
        assert!(matches!(
            session
                .commit_notebook_generation_continuing(prepared_c, &decision, |_| panic!(
                    "cancelled execution published another generation"
                ))
                .unwrap(),
            DurablePublicOwnerPublication::Refused { .. }
        ));
    }
    #[test]
    fn recovered_b_transfers_exact_generation_references_before_successor_reload() {
        use crate::session::{RecoveryRunAuthority, RecoverySuccessorAuthority};
        struct Successor {
            run: Arc<crate::session::recovery_test_fixture::TestRunOwner>,
            previous: RecoveryPublicOwner,
            next: RecoveryPublicOwner,
            session: tidepool_repr::SessionId,
            target: ScopeId,
        }
        impl RecoverySuccessorAuthority for Successor {
            fn validate_successor(
                &self,
                root: &Path,
                old: &RecoveryPublicOwner,
                new: &RecoveryPublicOwner,
                session: tidepool_repr::SessionId,
                target: ScopeId,
            ) -> std::io::Result<bool> {
                Ok(self.run.owns_run(root)?
                    && old == &self.previous
                    && new == &self.next
                    && session == self.session
                    && target == self.target)
            }
        }
        fn generation_session(
            recovery: &crate::session::recovery_test_fixture::RecoveryFixture,
            root: &Path,
        ) -> PersistentSession {
            let mut lib = SessionLib::open(
                tidepool_repr::SessionId(964),
                root.join("generation-session"),
                super::super::ModuleEnv::standalone_default(),
            )
            .unwrap();
            tidepool_testing::with_settlement(|settlement| {
                recovery.attach_root(&mut lib, settlement)
            })
            .unwrap();
            PersistentSession::new(Some(lib), 1024)
        }
        let root = tempfile::tempdir().unwrap();
        let recovery = crate::session::recovery_test_fixture::RecoveryFixture::create(root.path());
        let mut session = generation_session(&recovery, root.path());
        let actor = public_owner("root/generation-restart");
        let a = session.mint_isolated_scope();
        session
            .initialize_durable_public_scope(actor.clone(), a)
            .unwrap();
        let initial = session
            .prepare_notebook_generation(a, &actor, None, generation_refs(1), None)
            .unwrap();
        session
            .commit_notebook_generation(initial, &PublicationDecision::new(), |_| {})
            .unwrap();
        let head_a = session.active_notebook_generation(&actor).unwrap().unwrap();
        let b = session.mint_isolated_scope();
        let prepared = session
            .prepare_notebook_generation(b, &actor, Some(head_a), generation_refs(2), None)
            .unwrap();
        session
            .commit_notebook_generation(prepared, &PublicationDecision::new(), |_| {})
            .unwrap();
        let head_b = session.active_notebook_generation(&actor).unwrap().unwrap();
        assert_eq!(head_b.generation().get(), 2);
        drop(session);
        let reopened =
            crate::session::recovery_test_fixture::RecoveryFixture::reopen(recovery.owner.clone());
        let mut recovered = generation_session(&reopened, root.path());
        assert_eq!(
            recovered.active_notebook_generation(&actor).unwrap(),
            Some(head_b.clone())
        );
        let b = recovered.recover_public_scope(&head_b.owner).unwrap();
        let source = recovered.adopt_initial_notebook_scope(b).unwrap();
        assert_durable_execution(&mut recovered, &head_b.owner, &source);
        drop(source);
        drop(recovered);
        // Startup transfer happens before attaching any public owner in the
        // new incarnation. Inspecting B above must not change that contract.
        let mut recovered = generation_session(&reopened, root.path());
        let target = recovered.mint_isolated_scope();
        let old_lease = recovered.prepared_lexical_scope_lease(target).unwrap();
        let successor = RecoveryPublicOwner::new(
            &tidepool_repr::ActorPath::parse("root/generation-restart").unwrap(),
            2,
        )
        .unwrap();
        assert!(matches!(
            recovered
                .transfer_recovered_public_owner(
                    &head_b.owner,
                    successor.clone(),
                    target,
                    Arc::new(Successor {
                        run: reopened.owner.clone(),
                        previous: head_b.owner.clone(),
                        next: successor.clone(),
                        session: tidepool_repr::SessionId(964),
                        target,
                    })
                )
                .unwrap(),
            PublicManifestCommit::Durable
        ));
        assert!(recovered
            .validate_lexical_scope_lease(target, &old_lease)
            .is_err());
        assert!(recovered
            .active_notebook_generation(&actor)
            .unwrap()
            .is_none());
        let successor_head = recovered
            .active_notebook_generation(&successor)
            .unwrap()
            .unwrap();
        assert_eq!(successor_head.references, head_b.references);
        assert_eq!(successor_head.generation().get(), 1);
        assert!(matches!(
            recovered.begin_durable_private_execution(&head_b.owner, target),
            Err(SessionError::InvalidDurablePublicAdmission {
                reason: super::super::DurablePublicAdmissionFailure::MissingSurface,
                ..
            })
        ));
        let c = recovered.mint_isolated_scope();
        let prepared = recovered
            .prepare_notebook_generation(
                c,
                &successor,
                Some(successor_head),
                generation_refs(3),
                None,
            )
            .unwrap();
        let owner_c = prepared.owner().clone();
        recovered
            .commit_notebook_generation(prepared, &PublicationDecision::new(), |_| {})
            .unwrap();
        assert_eq!(
            recovered
                .active_notebook_generation(&successor)
                .unwrap()
                .unwrap()
                .owner,
            owner_c
        );
        let source = recovered.adopt_initial_notebook_scope(c).unwrap();
        assert_durable_execution(&mut recovered, &owner_c, &source);
    }
    #[test]
    fn prepared_generation_refuses_foreign_machine_with_matching_scope_and_snapshot() {
        let left_root = tempfile::tempdir().unwrap();
        let right_root = tempfile::tempdir().unwrap();
        fn empty_session(root: &Path) -> (PersistentSession, ScopeId, RecoveryPublicOwner) {
            let fixture = crate::session::recovery_test_fixture::RecoveryFixture::create(root);
            let mut lib = SessionLib::open(
                tidepool_repr::SessionId(971),
                root.join("session"),
                super::super::ModuleEnv::standalone_default(),
            )
            .unwrap();
            tidepool_testing::with_settlement(|settlement| {
                fixture.attach_root(&mut lib, settlement)
            })
            .unwrap();
            let mut session = PersistentSession::new(Some(lib), 1024);
            let scope = session.mint_isolated_scope();
            let owner = public_owner("root/matching-generations");
            session
                .initialize_durable_public_scope(owner.clone(), scope)
                .unwrap();
            (session, scope, owner)
        }
        let (mut left, a_left, actor) = empty_session(left_root.path());
        let (mut right, a_right, right_actor) = empty_session(right_root.path());
        for (session, scope, actor) in [
            (&mut left, a_left, &actor),
            (&mut right, a_right, &right_actor),
        ] {
            let initial = session
                .prepare_notebook_generation(scope, actor, None, generation_refs(1), None)
                .unwrap();
            session
                .commit_notebook_generation(initial, &PublicationDecision::new(), |_| {})
                .unwrap();
        }
        let left_head = left.active_notebook_generation(&actor).unwrap().unwrap();
        let right_head = right
            .active_notebook_generation(&right_actor)
            .unwrap()
            .unwrap();
        assert_eq!(left_head, right_head);
        let b_left = left.mint_isolated_scope();
        let b_right = right.mint_isolated_scope();
        assert_eq!(b_left, b_right);
        assert_eq!(
            left.public_visibility_snapshot_in(b_left),
            right.public_visibility_snapshot_in(b_right)
        );
        let prepared = left
            .prepare_notebook_generation(
                b_left,
                &actor,
                Some(left_head.clone()),
                generation_refs(2),
                None,
            )
            .unwrap();
        let decision = PublicationDecision::new();
        assert!(matches!(
            right.commit_notebook_generation(prepared, &decision, |_| panic!(
                "foreign generation installed"
            )),
            Err(SessionError::WrongPublicManifestTicket)
        ));
        assert_eq!(decision.phase(), crate::session::PublicationPhase::Running);
        assert_eq!(
            left.active_notebook_generation(&actor).unwrap(),
            Some(left_head)
        );
        assert_eq!(
            right.active_notebook_generation(&right_actor).unwrap(),
            Some(right_head)
        );
    }

    #[test]
    fn isolated_notebook_owns_an_empty_declaration_tip_until_retirement() {
        let dir = tempfile::tempdir().unwrap();
        let lib = SessionLib::open(
            tidepool_repr::SessionId(72),
            dir.path().join("session"),
            super::super::ModuleEnv::standalone_default(),
        )
        .unwrap();
        let mut session = PersistentSession::new(Some(lib), 1024);
        let lease = session.mint_notebook_scope_with_lease(None).unwrap();
        let scope = lease.scope();
        let tip = session.lib().tips.get(&scope).unwrap();
        assert_eq!(tip.tip, Generation(0));
        assert!(tip.exact_context.is_none());
        assert!(tip.initial_facades.is_none());
        drop(lease);
        session.reap_admission_leases();
        assert!(!session.scope_tree().is_live(scope));
        assert!(!session.lib().tips.contains_key(&scope));
    }

    #[test]
    fn notebook_scope_adoption_shares_one_retiring_owner_until_last_arc() {
        let mut session = PersistentSession::new(None, 1024);
        let first = session.mint_isolated_scope_with_lease().unwrap();
        let scope = first.scope();
        let second = session.adopt_initial_notebook_scope(scope).unwrap();
        assert!(Arc::ptr_eq(&first, &second));
        drop(first);
        session.reap_admission_leases();
        assert!(session.scope_tree().is_live(scope));
        drop(second);
        session.reap_admission_leases();
        assert!(!session.scope_tree().is_live(scope));
        assert!(
            matches!(session.adopt_initial_notebook_scope(scope), Err(SessionError::DeadScope(id)) if id == scope)
        );
    }

    #[test]
    fn certified_install_with_plan_reaches_the_source_transaction_seam() {
        use tidepool_codegen::prepared_program::CompiledProgram;
        let targets = super::super::prepared::tests::compile_source_publication_fixture();
        let mut session = PersistentSession::new(None, 1024 * 1024);
        let scope = session.mint_isolated_scope();
        let before_images = CompiledProgram::successful_image_compilations();
        let refused = session.install_runtime_target_in(scope, targets, "result");
        assert!(matches!(
            refused,
            Err(PreparedRuntimeError::SourceAdmission(
                super::super::SourceAdmissionError::MissingTransaction
            ))
        ));
        assert!(
            session.prepared().is_none(),
            "refusal precedes machine allocation"
        );
        assert_eq!(
            CompiledProgram::successful_image_compilations(),
            before_images,
            "missing transaction refuses before native image preparation"
        );

        let other = session.mint_notebook_scope_with_lease(None).unwrap();
        assert!(!Arc::ptr_eq(&targets.source, other.original_source()));
        for target_scope in [ScopeId::ROOT, other.scope()] {
            let before_visibility = session.public_visibility_snapshot_in(target_scope);
            let settled = session
                .with_source_compiler_transaction(
                    other.original_source().clone(),
                    tidepool_toolchain::artifacts::CompileWorkload::Foreground,
                    crate::CompilerTransactionCancellation::new(),
                    None,
                    |_| {},
                    |session, _| session.install_runtime_target_in(target_scope, targets, "result"),
                )
                .unwrap();
            assert!(
                matches!(
                    settled.action(),
                    Err(PreparedRuntimeError::SourceAdmission(
                        super::super::SourceAdmissionError::DifferentOriginalSource
                    ))
                ),
                "the output's actual source is required even when the target is ROOT"
            );
            assert!(matches!(
                settled.close(),
                crate::CompilerTransactionClose::NotStarted
            ));
            assert!(session.prepared().is_none());
            assert_eq!(
                session.public_visibility_snapshot_in(target_scope),
                before_visibility
            );
            assert_eq!(
                CompiledProgram::successful_image_compilations(),
                before_images,
                "a foreign source transaction cannot prepare images or install the output"
            );
        }
    }
}

#[cfg(test)]
mod maintained_binding_lifetime_properties {
    use super::*;
    use proptest::prelude::*;
    use proptest::test_runner::{Config, FileFailurePersistence, TestRunner};
    use std::cell::RefCell;
    use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

    const SOURCE_GENERATION: u64 = 12_100;
    const ALIAS_GENERATION: u64 = 12_101;
    const SHADOW_GENERATION: u64 = 12_102;
    const ROOTED_IDS: [u64; 3] = [12_100, 12_103, 12_104];
    const ALIAS_ID: u64 = 12_105;

    #[derive(Clone, Debug)]
    struct Plan {
        chain_capture: bool,
        guided_capture_first: Option<bool>,
        release_ranks: Vec<u8>,
        reads: Vec<(u8, u8)>,
    }

    fn plan() -> impl Strategy<Value = Plan> {
        (
            any::<bool>(),
            proptest::collection::vec(any::<u8>(), 6),
            proptest::collection::vec((0_u8..4, 0_u8..4), 1..20),
        )
            .prop_map(|(chain_capture, release_ranks, reads)| Plan {
                chain_capture,
                guided_capture_first: None,
                release_ranks,
                reads,
            })
    }

    #[derive(Clone, Debug)]
    struct ModelBinding {
        id: SessionVarId,
        name: String,
        module: SessionModule,
        identity: tidepool_repr::execution_schema::SymbolIdentity,
        handle_group: u8,
        owner: ScopeId,
    }

    #[derive(Clone, Debug, Default)]
    struct ModelScope {
        live: bool,
        visible: BTreeMap<String, SessionVarId>,
        custody: HashSet<SessionVarId>,
    }

    #[derive(Debug, Default)]
    struct Model {
        bindings: Vec<ModelBinding>,
        scopes: BTreeMap<ScopeId, ModelScope>,
        explicit: Vec<Option<HashSet<SessionVarId>>>,
        owner_retired: bool,
    }

    #[derive(Debug, Default, serde::Serialize)]
    struct Support {
        same_generation_originals: usize,
        same_generation_identity_pair: usize,
        shared_handle_bindings: usize,
        aliases: usize,
        shadows: usize,
        captures_before_shadow: usize,
        captures_after_shadow: usize,
        chained_captures: usize,
        explicit_alias_leases: usize,
        capture_releases: usize,
        explicit_releases: usize,
        pending_owner_bindings: usize,
        released_handles: usize,
        alias_hidden_from_capture: usize,
        held_root_receipts: usize,
        owner_retired_with_holders: usize,
        owner_retired_without_holders: usize,
        shared_pair_survived_member_eviction: usize,
        interface_survived_single_member: usize,
        capture_before_explicit_release: usize,
        explicit_before_capture_release: usize,
        chained_capture_outlived_issuer: usize,
        reads: usize,
        dead_scope_reads: usize,
    }

    fn model_live_ids(model: &Model) -> HashSet<SessionVarId> {
        let mut retained = HashSet::new();
        for scope in model.scopes.values().filter(|scope| scope.live) {
            retained.extend(scope.custody.iter().copied());
        }
        for lease in model.explicit.iter().flatten() {
            retained.extend(lease.iter().copied());
        }
        model
            .bindings
            .iter()
            .filter(|binding| !model.owner_retired || retained.contains(&binding.id))
            .map(|binding| binding.id)
            .collect()
    }

    fn model_handles(model: &Model, live: &HashSet<SessionVarId>) -> BTreeSet<u8> {
        model
            .bindings
            .iter()
            .filter(|binding| live.contains(&binding.id))
            .map(|binding| binding.handle_group)
            .collect()
    }

    fn alias_dependency_closure(
        alias: SessionVarId,
        source: SessionVarId,
    ) -> HashSet<SessionVarId> {
        HashSet::from([alias, source])
    }

    fn check_state(
        state: &PersistentSession,
        model: &Model,
        handles: &BTreeMap<u8, tidepool_codegen::prepared_program::PreparedHandle>,
        interfaces: &HashMap<SessionModule, Arc<[u8]>>,
    ) -> HashSet<SessionVarId> {
        let expected_live = model_live_ids(model);
        let actual_live: HashSet<_> = state.bindings().iter_live().map(|entry| entry.id).collect();
        assert_eq!(actual_live, expected_live, "live binding IDs");
        for binding in &model.bindings {
            match state.bindings().get(binding.id) {
                Some(actual) => {
                    assert!(expected_live.contains(&binding.id));
                    assert_eq!(
                        actual.name.0, binding.name,
                        "binding name for {:?}",
                        binding.id
                    );
                    assert_eq!(
                        actual.module, binding.module,
                        "binding module for {:?}",
                        binding.id
                    );
                    assert_eq!(
                        actual.value.identity, binding.identity,
                        "binding identity for {:?}",
                        binding.id
                    );
                    assert_eq!(
                        actual.scope, binding.owner,
                        "binding owner for {:?}",
                        binding.id
                    );
                    assert_eq!(
                        actual.value.handle, handles[&binding.handle_group],
                        "actual adopted handle for {:?}",
                        binding.id
                    );
                }
                None => assert!(!expected_live.contains(&binding.id)),
            }
        }

        assert_eq!(
            state
                .live_val_modules()
                .into_iter()
                .collect::<BTreeSet<_>>(),
            model
                .bindings
                .iter()
                .filter(|binding| expected_live.contains(&binding.id))
                .map(|binding| binding.module.module_name())
                .collect(),
            "live interface modules"
        );

        let expected_pairs: BTreeSet<_> = model
            .bindings
            .iter()
            .filter(|binding| expected_live.contains(&binding.id))
            .map(|binding| (binding.identity.clone(), binding.module.gen().0))
            .collect();
        assert_eq!(
            state
                .binding_index
                .prepared_retained()
                .into_iter()
                .collect::<BTreeSet<_>>(),
            expected_pairs,
            "prepared identity/generation pairs"
        );
        for binding in &model.bindings {
            let eligible: Vec<_> = model
                .bindings
                .iter()
                .filter(|candidate| {
                    candidate.identity == binding.identity && expected_live.contains(&candidate.id)
                })
                .collect();
            let newest = eligible
                .iter()
                .map(|candidate| candidate.module.gen().0)
                .max();
            match (
                state
                    .binding_index
                    .resolve_prepared(&binding.identity, None),
                newest,
            ) {
                (Some(id), Some(generation)) => assert!(eligible.iter().any(|candidate| {
                    candidate.id == id && candidate.module.gen().0 == generation
                })),
                (None, None) => {}
                (actual, expected) => panic!(
                    "prepared resolution mismatch for {:?}: {actual:?}, newest {expected:?}",
                    binding.identity
                ),
            }
        }

        for (scope_id, scope) in &model.scopes {
            for name in ["source", "pair", "other", "alias"] {
                let expected = scope
                    .live
                    .then(|| scope.visible.get(name).copied())
                    .flatten()
                    .filter(|id| expected_live.contains(id));
                assert_eq!(
                    state.resolve_in(*scope_id, name).map(|entry| entry.id),
                    expected,
                    "resolve_in({scope_id:?}, {name})"
                );
            }
        }

        for (module, bytes) in interfaces {
            let is_live = model
                .bindings
                .iter()
                .any(|binding| binding.module == *module && expected_live.contains(&binding.id));
            assert_eq!(
                state.retained_value_interface(*module),
                is_live.then_some(bytes),
                "retained test interface for {module:?}"
            );
        }

        let expected_handles = model_handles(model, &expected_live);
        assert_eq!(state.value_handle_count(), expected_handles.len());
        for (group, handle) in handles {
            let actual = state
                .prepared()
                .and_then(|engine| engine.prepared_handle_of(handle.raw()));
            assert_eq!(
                actual.is_some(),
                expected_handles.contains(group),
                "prepared handle group {group}"
            );
            if let Some(actual) = actual {
                assert_eq!(actual, *handle);
            }
        }
        expected_live
    }

    fn capture_model(
        model: &mut Model,
        capture: ScopeId,
        parent: ScopeId,
        visible: BTreeMap<String, SessionVarId>,
    ) {
        let parent_scope = model.scopes.get(&parent).expect("live parent modeled");
        model.scopes.insert(
            capture,
            ModelScope {
                live: true,
                visible,
                custody: parent_scope.custody.clone(),
            },
        );
    }

    fn captured_visible(
        visible: &BTreeMap<String, SessionVarId>,
    ) -> BTreeMap<String, SessionVarId> {
        visible
            .iter()
            .filter(|(name, _)| name.as_str() != "alias")
            .map(|(name, id)| (name.clone(), *id))
            .collect()
    }

    fn owner_custody(model: &Model, owner: ScopeId) -> HashSet<SessionVarId> {
        let mut custody: HashSet<_> = model
            .bindings
            .iter()
            .filter(|binding| binding.owner == owner)
            .map(|binding| binding.id)
            .collect();
        if let Some(alias) = model
            .bindings
            .iter()
            .find(|binding| binding.name == "alias")
        {
            // This fixture publishes one alias whose sole dependency is source.
            custody.insert(SessionVarId::from_extract(ROOTED_IDS[0]));
            custody.insert(alias.id);
        }
        custody
    }

    fn run_history(plan: Plan) -> Support {
        let mut state = PersistentSession::new(None, 64 * 1024);
        let mut support = Support::default();
        let owner = state.mint_isolated_scope();
        let mut source_identity = super::super::prepared::tests::rooted_publication_fixture(
            &mut state,
            "source",
            SOURCE_GENERATION,
        );
        let source_handle = source_identity.value.handle;
        source_identity.value.identity.occurrence = "source".into();
        let source_identity = source_identity.value.identity.clone();
        source_identity_entry(&mut state, owner, source_identity.clone(), source_handle);
        support.same_generation_originals += 1;
        support.same_generation_identity_pair += 1;
        support.shared_handle_bindings += 1;

        let source_id = SessionVarId::from_extract(ROOTED_IDS[0]);
        let source_value = tidepool_codegen::binding_table::BoundValue {
            handle: source_handle,
            identity: source_identity.clone(),
        };
        let alias_module = SessionModule::val(tidepool_repr::Generation(ALIAS_GENERATION));
        let mut alias_identity = source_identity.clone();
        alias_identity.module = alias_module.module_name();
        alias_identity.occurrence = "alias".into();
        let mut alias_value = source_value.clone();
        alias_value.identity = alias_identity.clone();
        let alias_shares_source_handle = alias_value.handle == source_handle;
        let alias_id = SessionVarId::from_extract(ALIAS_ID);
        tidepool_testing::with_settlement(|settlement| {
            state.publish_alias_in(
                owner,
                BindingEntry {
                    name: tidepool_repr::BindingName("alias".into()),
                    id: alias_id,
                    module: alias_module,
                    value: alias_value,
                    type_display: None,
                    defining_expr: None,
                    scope: owner,
                },
                source_id,
                settlement,
            )
        })
        .unwrap();
        support.aliases += 1;
        support.shared_handle_bindings += usize::from(alias_shares_source_handle);

        let source_module = SessionModule::val(tidepool_repr::Generation(SOURCE_GENERATION));
        let mut model = Model::default();
        let source_model = ModelBinding {
            id: source_id,
            name: "source".into(),
            module: source_module,
            identity: source_identity.clone(),
            handle_group: 0,
            owner,
        };
        let alias_model = ModelBinding {
            id: alias_id,
            name: "alias".into(),
            module: alias_module,
            identity: alias_identity,
            handle_group: 0,
            owner,
        };
        model.bindings.extend([source_model, alias_model]);
        let mut visible = BTreeMap::from([
            ("source".to_owned(), source_id),
            ("alias".to_owned(), alias_id),
        ]);
        model.scopes.insert(
            owner,
            ModelScope {
                live: true,
                visible: visible.clone(),
                custody: owner_custody(&model, owner),
            },
        );

        let before = state.mint_detached_scope(owner).unwrap();
        capture_model(&mut model, before, owner, captured_visible(&visible));
        assert!(state.resolve_in(before, "alias").is_none());
        support.captures_before_shadow += 1;
        support.alias_hidden_from_capture +=
            usize::from(state.resolve_in(before, "alias").is_none());

        let mut other_identity = source_identity.clone();
        other_identity.occurrence = "other".into();
        for (name, id, identity) in [
            ("pair", ROOTED_IDS[1], source_identity.clone()),
            ("other", ROOTED_IDS[2], other_identity.clone()),
        ] {
            let mut value = source_value.clone();
            value.identity = identity.clone();
            state
                .bind_in(
                    owner,
                    BindingEntry {
                        name: tidepool_repr::BindingName(name.into()),
                        id: SessionVarId::from_extract(id),
                        module: source_module,
                        value,
                        type_display: None,
                        defining_expr: None,
                        scope: owner,
                    },
                )
                .unwrap();
            support.same_generation_originals += 1;
            let bound_handle = state
                .bindings()
                .get(SessionVarId::from_extract(id))
                .unwrap()
                .value
                .handle;
            support.shared_handle_bindings += usize::from(bound_handle == source_handle);
            if identity == source_identity {
                support.same_generation_identity_pair += 1;
            }
        }
        model.bindings.extend([
            ModelBinding {
                id: SessionVarId::from_extract(ROOTED_IDS[1]),
                name: "pair".into(),
                module: source_module,
                identity: source_identity.clone(),
                handle_group: 0,
                owner,
            },
            ModelBinding {
                id: SessionVarId::from_extract(ROOTED_IDS[2]),
                name: "other".into(),
                module: source_module,
                identity: other_identity,
                handle_group: 0,
                owner,
            },
        ]);
        visible.insert("pair".into(), SessionVarId::from_extract(ROOTED_IDS[1]));
        visible.insert("other".into(), SessionVarId::from_extract(ROOTED_IDS[2]));
        model.scopes.get_mut(&owner).unwrap().visible = visible.clone();
        model.scopes.get_mut(&owner).unwrap().custody = owner_custody(&model, owner);

        let mut shadow = super::super::prepared::tests::rooted_publication_fixture(
            &mut state,
            "source",
            SHADOW_GENERATION,
        );
        let shadow_handle = shadow.value.handle;
        shadow.value.identity = source_identity.clone();
        shadow.scope = owner;
        state.bind_in(owner, shadow).unwrap();
        support.shadows += 1;
        let shadow_id = SessionVarId::from_extract(SHADOW_GENERATION);
        let shadow_binding = ModelBinding {
            id: shadow_id,
            name: "source".into(),
            module: SessionModule::val(tidepool_repr::Generation(SHADOW_GENERATION)),
            identity: source_identity.clone(),
            handle_group: 1,
            owner,
        };
        model.bindings.push(shadow_binding.clone());
        visible.insert("source".into(), shadow_id);
        model.scopes.get_mut(&owner).unwrap().visible = visible.clone();
        model.scopes.get_mut(&owner).unwrap().custody = owner_custody(&model, owner);

        let after = state.mint_detached_scope(owner).unwrap();
        capture_model(&mut model, after, owner, captured_visible(&visible));
        support.captures_after_shadow += 1;
        let chained = if plan.chain_capture {
            let capture = state.mint_detached_scope(before).unwrap();
            let chain_visible = model.scopes[&before].visible.clone();
            capture_model(&mut model, capture, before, chain_visible);
            support.chained_captures += 1;
            Some(capture)
        } else {
            None
        };

        // These fixture bytes exercise generation/interface lifetime only; they
        // are not Haskell compiler authority or checked-interface evidence.
        let scope_ids = [owner, before, after]
            .into_iter()
            .chain(chained)
            .collect::<BTreeSet<_>>();
        assert_eq!(scope_ids.len(), 3 + usize::from(chained.is_some()));
        for scope in &scope_ids {
            assert!(state.scope_tree().is_live(*scope));
            assert_eq!(state.scope_tree().parent_of(*scope), None);
        }

        let modules = [source_module, alias_module, shadow_binding.module];
        let interfaces: HashMap<_, _> = modules
            .into_iter()
            .enumerate()
            .map(|(index, module)| {
                let bytes: Arc<[u8]> = Arc::from([index as u8 + 17]);
                state.retain_fixture_value_interface(module, bytes.clone());
                (module, bytes)
            })
            .collect();

        let alias_lease_baseline = state.bindings().lease_count(alias_id);
        let source_lease_baseline = state.bindings().lease_count(source_id);
        let expected_lease = alias_dependency_closure(alias_id, source_id);
        let first_lease = state.acquire_binding_leases([alias_id]);
        assert_eq!(first_lease, expected_lease);
        assert_eq!(
            state.bindings().lease_count(alias_id),
            alias_lease_baseline + 1
        );
        assert_eq!(
            state.bindings().lease_count(source_id),
            source_lease_baseline + 1
        );
        let second_lease = state.acquire_binding_leases([alias_id]);
        assert_eq!(second_lease, expected_lease);
        assert_eq!(
            state.bindings().lease_count(alias_id),
            alias_lease_baseline + 2
        );
        assert_eq!(
            state.bindings().lease_count(source_id),
            source_lease_baseline + 2
        );
        model.explicit = vec![Some(expected_lease.clone()), Some(expected_lease)];
        support.explicit_alias_leases = 2;

        let handles = BTreeMap::from([(0, source_handle), (1, shadow_handle)]);
        let live = check_state(&state, &model, &handles, &interfaces);
        assert_eq!(live.len(), 5);

        let captures = [Some(before), Some(after), chained];
        let mut explicit_sets = vec![Some(first_lease), Some(second_lease)];
        let mut actions = (0_u8..6).collect::<Vec<_>>();
        // Every generated action executes. An absent optional capture has no
        // retirement action, and broad histories allow the owner to go last.
        if chained.is_none() {
            actions.retain(|action| *action != 3);
        }
        actions.sort_by_key(|action| {
            let Some(capture_first) = plan.guided_capture_first else {
                return (0, 0, 0, plan.release_ranks[usize::from(*action)], *action);
            };
            if *action == 0 {
                (0_u8, 0_u8, 0_u8, 0_u8, *action)
            } else {
                let capture = (1..=3).contains(action);
                let partition = if capture_first {
                    if capture {
                        1
                    } else {
                        2
                    }
                } else if capture {
                    2
                } else {
                    1
                };
                let capture_tier = if capture { u8::from(*action == 1) } else { 0 };
                (
                    1,
                    partition,
                    capture_tier,
                    plan.release_ranks[usize::from(*action)],
                    *action,
                )
            }
        });
        let capture_position = actions
            .iter()
            .position(|action| (1..=3).contains(action))
            .unwrap();
        let explicit_position = actions.iter().position(|action| *action >= 4).unwrap();
        if capture_position < explicit_position {
            support.capture_before_explicit_release += 1;
        } else {
            support.explicit_before_capture_release += 1;
        }
        for action in actions {
            let before_live = model_live_ids(&model);
            let before_handles = model_handles(&model, &before_live);
            let before_roots = state.persistent_roots_count();
            let released_roots = match action {
                0 => {
                    let receipt = state.retire_scope(owner);
                    model.owner_retired = true;
                    model.scopes.get_mut(&owner).unwrap().live = false;
                    let retained = model_live_ids(&model);
                    support.pending_owner_bindings += retained.len();
                    support.owner_retired_with_holders += usize::from(!retained.is_empty());
                    support.owner_retired_without_holders += usize::from(retained.is_empty());
                    receipt.roots_released
                }
                1..=3 => {
                    let index = usize::from(action - 1);
                    if let Some(scope) = captures[index] {
                        let receipt = state.retire_scope(scope);
                        model.scopes.get_mut(&scope).unwrap().live = false;
                        support.capture_releases += 1;
                        receipt.roots_released
                    } else {
                        0
                    }
                }
                4..=5 => {
                    let index = usize::from(action - 4);
                    if let Some(lease) = explicit_sets[index].take() {
                        let prior_counts: HashMap<_, _> = lease
                            .iter()
                            .map(|id| (*id, state.bindings().lease_count(*id)))
                            .collect();
                        let mut ids = lease.iter().copied().collect::<Vec<_>>();
                        ids.sort_by_key(|id| id.raw());
                        if plan.release_ranks[usize::from(action)] % 2 != 0 {
                            ids.reverse();
                        }
                        let released = state.release_binding_leases(ids);
                        let released_roots = state.release_binding_roots(released);
                        model.explicit[index] = None;
                        for id in lease {
                            assert_eq!(
                                state.bindings().lease_count(id),
                                prior_counts[&id].saturating_sub(1),
                                "explicit lease decrement for {id:?}"
                            );
                        }
                        support.explicit_releases += 1;
                        released_roots
                    } else {
                        0
                    }
                }
                _ => unreachable!(),
            };
            let after_live = model_live_ids(&model);
            let after_handles = model_handles(&model, &after_live);
            let expected_released = before_handles.difference(&after_handles).count();
            assert_eq!(released_roots, expected_released, "release action {action}");
            assert_eq!(
                before_roots - state.persistent_roots_count(),
                released_roots,
                "GC-root ledger delta for action {action}"
            );
            support.held_root_receipts +=
                usize::from(expected_released == 0 && !before_handles.is_empty());
            support.released_handles += expected_released;
            check_state(&state, &model, &handles, &interfaces);
            if let Some(scope) = chained {
                support.chained_capture_outlived_issuer +=
                    usize::from(model.scopes[&scope].live && !model.scopes[&before].live);
            }
            let after_source = after_live.contains(&source_id);
            let after_pair = after_live.contains(&SessionVarId::from_extract(ROOTED_IDS[1]));
            if after_source && !after_pair {
                support.shared_pair_survived_member_eviction += 1;
                if state.retained_value_interface(source_module).is_some() {
                    support.interface_survived_single_member += 1;
                }
            }

            for &(scope_selector, name_selector) in &plan.reads {
                let query_scopes = [owner, before, after, chained.unwrap_or(before)];
                let query_names = ["source", "pair", "other", "alias"];
                let scope = query_scopes[usize::from(scope_selector) % query_scopes.len()];
                let name = query_names[usize::from(name_selector) % query_names.len()];
                let scope_model = &model.scopes[&scope];
                let expected = scope_model
                    .live
                    .then(|| scope_model.visible.get(name).copied())
                    .flatten()
                    .filter(|id| after_live.contains(id));
                assert_eq!(
                    state.resolve_in(scope, name).map(|entry| entry.id),
                    expected,
                    "generated read {scope:?}/{name} after action {action}"
                );
                support.reads += 1;
                support.dead_scope_reads += usize::from(!scope_model.live);
            }
        }

        assert_eq!(support.same_generation_originals, 3);
        assert_eq!(support.same_generation_identity_pair, 2);
        assert_eq!(support.shared_handle_bindings, 4);
        assert_eq!(support.aliases, 1);
        assert_eq!(support.shadows, 1);
        assert_eq!(support.captures_before_shadow, 1);
        assert_eq!(support.captures_after_shadow, 1);
        assert_eq!(support.explicit_alias_leases, 2);
        assert_eq!(support.capture_releases, 2 + support.chained_captures);
        assert_eq!(support.explicit_releases, 2);
        assert_eq!(support.released_handles, 2);
        assert_eq!(support.alias_hidden_from_capture, 1);
        assert_eq!(
            model_live_ids(&model),
            HashSet::new(),
            "support: {support:?}"
        );
        assert_eq!(state.value_handle_count(), 0, "support: {support:?}");
        assert!(state.live_val_modules().is_empty());

        let old_raw = source_handle.raw();
        let fresh =
            super::super::prepared::tests::rooted_publication_fixture(&mut state, "fresh", 12_200);
        let fresh_handle = fresh.value.handle;
        assert_ne!(
            old_raw,
            fresh_handle.raw(),
            "released handle identity cannot revive"
        );
        assert!(state
            .prepared()
            .unwrap()
            .prepared_handle_of(old_raw)
            .is_none());
        let fresh_scope = state.mint_isolated_scope();
        assert!(
            !scope_ids.contains(&fresh_scope),
            "scope identity cannot revive"
        );
        state.bind_in(fresh_scope, fresh).unwrap();
        assert_eq!(state.retire_scope(fresh_scope).roots_released, 1);
        assert_eq!(state.value_handle_count(), 0);
        support
    }

    fn source_identity_entry(
        state: &mut PersistentSession,
        owner: ScopeId,
        identity: tidepool_repr::execution_schema::SymbolIdentity,
        handle: tidepool_codegen::prepared_program::PreparedHandle,
    ) {
        state
            .bind_in(
                owner,
                BindingEntry {
                    name: tidepool_repr::BindingName("source".into()),
                    id: SessionVarId::from_extract(ROOTED_IDS[0]),
                    module: SessionModule::val(tidepool_repr::Generation(SOURCE_GENERATION)),
                    value: tidepool_codegen::binding_table::BoundValue { handle, identity },
                    type_display: None,
                    defining_expr: None,
                    scope: owner,
                },
            )
            .unwrap();
    }

    fn config() -> Config {
        let mut config = Config::default();
        if std::env::var_os("PROPTEST_MAX_SHRINK_ITERS").is_none() {
            config.max_shrink_iters = 4096;
        }
        if let Some(path) = option_env!("TIDEPOOL_PROPTEST_REGRESSIONS") {
            config.failure_persistence = Some(Box::new(FileFailurePersistence::Direct(path)));
        }
        config
    }

    #[derive(Default, serde::Serialize)]
    struct Observed {
        callbacks: usize,
        completed_histories: usize,
        chained_histories: usize,
        owner_with_holders: usize,
        owner_without_holders: usize,
        partial_generation_survival: usize,
        chained_capture_outlived_issuer: usize,
        reads: usize,
        dead_scope_reads: usize,
    }

    #[test]
    fn actual_binding_lifetime_histories_match_rooted_model() {
        // Apply contextual campaign controls after selecting native persistence.
        let mut config = proptest::test_runner::contextualize_config(config());
        config.source_file = Some(file!());
        config.test_name = Some(concat!(
            module_path!(),
            "::actual_binding_lifetime_histories_match_rooted_model"
        ));
        let configuration = format!("{config:?}");
        let cases = config.cases;
        let observed = RefCell::new(Observed::default());
        let result = TestRunner::new(config).run(&plan(), |history| {
            observed.borrow_mut().callbacks += 1;
            let support = run_history(history);
            let mut observed = observed.borrow_mut();
            observed.completed_histories += 1;
            observed.chained_histories += usize::from(support.chained_captures != 0);
            observed.owner_with_holders += support.owner_retired_with_holders;
            observed.owner_without_holders += support.owner_retired_without_holders;
            observed.partial_generation_survival += support.interface_survived_single_member;
            observed.chained_capture_outlived_issuer += support.chained_capture_outlived_issuer;
            observed.reads += support.reads;
            observed.dead_scope_reads += support.dead_scope_reads;
            Ok(())
        });
        // Callback counts include persisted replay and shrinking. Explicit
        // cases=0 remains a valid replay setting; qualification checks counts.
        eprintln!(
            "binding_lifetime_campaign={}",
            serde_json::json!({
                "configured_cases": cases,
                "configuration": configuration,
                "observation_scope": "runner callbacks in this process, including replay and shrinking",
                "observed": &*observed.borrow(),
            })
        );
        if let Err(error) = result {
            panic!("actual binding lifetime property failed: {error}");
        }
    }

    #[test]
    fn guided_actual_release_partitions_retain_pair_and_alias_custody() {
        for chain_capture in [false, true] {
            for capture_first in [true, false] {
                let support = run_history(Plan {
                    chain_capture,
                    guided_capture_first: Some(capture_first),
                    release_ranks: if capture_first {
                        vec![0, 4, 0, 2, 3, 4]
                    } else {
                        vec![0, 3, 2, 4, 0, 1]
                    },
                    reads: vec![(0, 0), (1, 3), (2, 1), (3, 2)],
                });
                assert_eq!(support.owner_retired_with_holders, 1, "{support:?}");
                assert!(support.held_root_receipts > 0, "{support:?}");
                assert!(
                    support.shared_pair_survived_member_eviction > 0,
                    "{support:?}"
                );
                assert!(support.interface_survived_single_member > 0, "{support:?}");
                if capture_first {
                    assert_eq!(support.capture_before_explicit_release, 1, "{support:?}");
                    assert_eq!(support.explicit_before_capture_release, 0, "{support:?}");
                } else {
                    assert_eq!(support.explicit_before_capture_release, 1, "{support:?}");
                    assert_eq!(support.capture_before_explicit_release, 0, "{support:?}");
                }
                eprintln!(
                    "actual binding lifetime partition chain={chain_capture} capture_first={capture_first}: {support:?}"
                );
            }
        }
        for release_ranks in [vec![0, 1, 4, 5, 2, 3], vec![5, 0, 1, 2, 3, 4]] {
            let support = run_history(Plan {
                chain_capture: true,
                guided_capture_first: None,
                release_ranks,
                reads: vec![(0, 3), (1, 0), (3, 0)],
            });
            assert!(support.chained_capture_outlived_issuer > 0, "{support:?}");
            assert!(
                support.owner_retired_with_holders > 0 || support.owner_retired_without_holders > 0,
                "{support:?}"
            );
            eprintln!("actual binding lifetime broad release partition: {support:?}");
        }
    }
}

impl PersistentSession {
    pub(crate) fn admit_source_lease(
        &self,
        lease: Arc<super::RuntimeLexicalScopeLease>,
    ) -> Result<(), super::SourceAdmissionError> {
        self.source_transaction
            .as_ref()
            .ok_or(super::SourceAdmissionError::MissingTransaction)?
            .admit(Some(lease))
    }

    pub(super) fn admit_source_work_in(
        &mut self,
        scope: ScopeId,
    ) -> Result<(), super::SourceAdmissionError> {
        if let Some(owner) = &self.source_transaction {
            let target = (scope != ScopeId::ROOT)
                .then(|| self.source_lease_in(scope))
                .transpose()?;
            owner.admit(target)?;
            return Ok(());
        }
        Err(super::SourceAdmissionError::MissingTransaction)
    }

    pub fn active_notebook_generation(
        &self,
        actor: &super::RecoveryPublicOwner,
    ) -> Result<Option<super::ActiveNotebookGeneration>, SessionError> {
        let state = self
            .lib()
            .durable_graph
            .as_ref()
            .ok_or(SessionError::WrongPublicManifestTicket)?;
        state
            .store
            .active_notebook_generation(state.domain_id, actor)
            .map_err(|e| SessionError::RecoveryStore(Box::new(e)))
    }
    /// Bootstrap binds an already published captured surface. Replacement
    /// generations must use an isolated, empty notebook scope.
    pub fn prepare_notebook_generation(
        &mut self,
        scope: ScopeId,
        actor: &super::RecoveryPublicOwner,
        expected: Option<super::ActiveNotebookGeneration>,
        references: super::DurableGenerationReferences,
        source: Option<super::RuntimePublishedSource>,
    ) -> Result<super::PreparedNotebookGeneration, SessionError> {
        references.validate()?;
        if expected.is_none() && source.is_some() {
            return Err(SessionError::WrongPublicManifestTicket);
        }
        let source = source
            .map(|selection| {
                let context =
                    tidepool_toolchain::declaration_join::ExactDeclarationContext::empty()
                        .with_published_source_originals(selection.selection())?;
                Ok::<_, SessionError>(super::notebook_generation::PreparedGenerationSource {
                    selection,
                    context: super::recovery::ScopedCompilerContext::new(Arc::new(context)),
                })
            })
            .transpose()?;
        let snapshot = self
            .public_visibility_snapshot_in(scope)
            .ok_or(SessionError::DeadScope(scope))?;
        if scope == ScopeId::ROOT
            || expected
                .as_ref()
                .is_some_and(|head| head.owner.actor_owner() != actor.actor_owner())
        {
            return Err(SessionError::WrongPublicManifestTicket);
        }
        if expected.is_some()
            && (self.scope_tree().parent_of(scope).is_some()
                || snapshot.declaration_tip.0 != 0
                || !snapshot.bindings.is_empty()
                || !snapshot.source_instances.is_empty()
                || self.lib().current_exact_context_in(scope).is_some())
        {
            return Err(SessionError::WrongPublicManifestTicket);
        }
        let id = match &expected {
            Some(head) => head.generation().next()?,
            None => super::NotebookGenerationId::INITIAL,
        };
        let owner = actor.for_notebook_generation(id);
        let state = self
            .lib()
            .durable_graph
            .as_ref()
            .ok_or(SessionError::WrongPublicManifestTicket)?;
        if state
            .store
            .active_notebook_generation(state.domain_id, actor)
            .map_err(|e| SessionError::RecoveryStore(Box::new(e)))?
            != expected
        {
            return Err(SessionError::WrongPublicManifestTicket);
        }
        let (graph, context) = super::recovery_hydration::stage_public_compiler_context(
            &state.graph,
            &state.artifact_root,
            source.as_ref().map(|seed| &seed.context),
            None,
        )?;
        let source_root = context.as_ref().map(|context| context.root().clone());
        let mut candidate = graph.candidate();
        let epoch = if expected.is_none() {
            let surface = state
                .graph
                .surface(&owner)
                .map_err(|e| super::recovery::graph_error(&state.path, e))?
                .ok_or(SessionError::WrongPublicManifestTicket)?;
            if self.lib().durable_public_scopes.get(&owner) != Some(&scope) {
                return Err(SessionError::WrongPublicManifestTicket);
            }
            surface.epoch
        } else {
            let mut surface = super::recovery::RecoveryPublicSurface::empty(owner.clone());
            surface.context_root = source_root;
            surface.epoch = snapshot
                .epoch
                .checked_add(1)
                .ok_or(SessionError::WrongPublicManifestTicket)?;
            let epoch = surface.epoch;
            candidate
                .replace_surface(surface)
                .map_err(|e| super::recovery::graph_error(&state.path, e))?;
            epoch
        };
        let mut staged = candidate
            .prepare(state.store_revision, state.allocation_ceiling)
            .map_err(|e| super::recovery::graph_error(&state.path, e))?;
        let next = super::ActiveNotebookGeneration { owner, references };
        staged.prepared.generation_change = Some(super::recovery_store::PreparedGenerationChange {
            expected: expected.clone(),
            next: next.clone(),
        });
        let staged = staged
            .with_compiler_context(context)
            .map_err(|e| super::recovery::graph_error(&state.path, e))?;
        let compiler_key = self.compile_view_key_in(scope);
        Ok(super::PreparedNotebookGeneration {
            owner_stamp: super::OwnerStamp::capture(self.admission_owner()),
            domain: state.domain_id,
            database_id: state.store.database_id(),
            staged,
            scope,
            epoch,
            snapshot,
            next,
            expected,
            source,
            compiler_key,
        })
    }

    /// Capture the prospective World from this owner's exact staged B facts.
    pub(super) fn capture_notebook_generation_world(
        &self,
        prepared: &super::PreparedNotebookGeneration,
        original_source: &Arc<super::RuntimeOriginalSource>,
        residency: super::ResidentSessionResidency,
        hidden: impl Fn(tidepool_repr::SessionVarId) -> bool,
    ) -> Result<super::AdmittedInspectionWorld, SessionError> {
        residency.validate_for(self)?;
        let target = self.source_lease_in(prepared.scope)?;
        if !Arc::ptr_eq(target.original_source(), original_source) {
            return Err(super::SourceAdmissionError::ForeignTransaction.into());
        }
        if !prepared.owner_stamp.matches(self.admission_owner())
            || self.public_visibility_snapshot_in(prepared.scope).as_ref()
                != Some(&prepared.snapshot)
            || self.compile_view_key_in(prepared.scope).as_ref() != prepared.compiler_key.as_ref()
        {
            return Err(SessionError::WrongPublicManifestTicket);
        }
        if let Some(source) = &prepared.source {
            tidepool_toolchain::timing::record_host_work(
                tidepool_toolchain::timing::HostWorkCounter::ColdBootstrap,
                1,
            );
            return Ok(super::inspection::AdmittedInspectionWorld {
                custody: super::inspection::InspectionWorldCustody {
                    original_source: original_source.clone(), target: target.clone(), residency,
                },
                base: super::inspection::InspectionWorldBase {
                    scope: prepared.scope,
                    key: prepared.prospective_compiler_key()?,
                    binding_snapshot: prepared.snapshot.source_selection.clone(),
                    owner: self.admission_owner().clone(),
                    epoch: self.admission_owner().epoch(),
                    source: Arc::new(prepared.next.references.source.clone()),
                    original_source: super::inspection::InspectionWorldSourceObservation::new(original_source),
                    target: super::inspection::InspectionWorldLeaseObservation::new(&target),
                },
                observation: None,
                inputs: super::inspection::InspectionWorldInputs::Cold {
                    // This generation starts in a separately admitted empty scope.
                    completion: None,
                    primary: Some(source.context.exact().clone()),
                    bindings: tidepool_toolchain::compiler_world::VisibleWorldBindings::from_published_bindings(
                        prepared.scope.0,
                        Vec::new(),
                    )?,
                    lexical: self.capture_compiler_world_lexical_in(prepared.scope)?,
                },
            });
        }
        let mut admitted = self.capture_inspection_world_in(
            prepared.scope,
            &prepared.next.references.source,
            original_source,
            residency,
            hidden,
        )?;
        admitted.base.key = prepared.prospective_compiler_key()?;
        admitted.base.binding_snapshot = prepared.snapshot.source_selection.clone();
        Ok(admitted)
    }

    /// Publication consumes the same durable candidate that acquired its World.
    pub fn commit_notebook_generation_with_world(
        &mut self,
        prepared: super::PreparedNotebookGenerationWithWorld,
        publication: &Arc<super::PublicationDecision>,
        source: &super::RuntimeSourcePublicationView,
        on_visible: impl FnOnce(Arc<super::RuntimeDurablePublicReadiness>),
    ) -> Result<super::DurablePublicOwnerPublication, SessionError> {
        self.commit_notebook_generation_world_mode(prepared, publication, source, on_visible, false)
    }

    pub fn commit_notebook_generation_with_world_continuing(
        &mut self,
        prepared: super::PreparedNotebookGenerationWithWorld,
        publication: &Arc<super::PublicationDecision>,
        source: &super::RuntimeSourcePublicationView,
        on_visible: impl FnOnce(Arc<super::RuntimeDurablePublicReadiness>),
    ) -> Result<super::DurablePublicOwnerPublication, SessionError> {
        self.commit_notebook_generation_world_mode(prepared, publication, source, on_visible, true)
    }

    fn commit_notebook_generation_world_mode(
        &mut self,
        prepared: super::PreparedNotebookGenerationWithWorld,
        publication: &Arc<super::PublicationDecision>,
        source: &super::RuntimeSourcePublicationView,
        on_visible: impl FnOnce(Arc<super::RuntimeDurablePublicReadiness>),
        continuing: bool,
    ) -> Result<super::DurablePublicOwnerPublication, SessionError> {
        let super::PreparedNotebookGenerationWithWorld { prepared, world } = prepared;
        let target = world.custody.target.clone();
        source.with_current(&target, || {
            self.commit_notebook_generation_with_completion(
                prepared,
                publication,
                on_visible,
                continuing,
                Some(world),
            )
        })?
    }

    /// The caller holds its generation issuance fence through this operation.
    /// The callback only installs prepared live leases; it must not await.
    pub fn commit_notebook_generation(
        &mut self,
        prepared: super::PreparedNotebookGeneration,
        publication: &Arc<super::PublicationDecision>,
        on_visible: impl FnOnce(Arc<super::RuntimeDurablePublicReadiness>),
    ) -> Result<super::DurablePublicOwnerPublication, SessionError> {
        self.commit_notebook_generation_with_completion(
            prepared,
            publication,
            on_visible,
            false,
            None,
        )
    }

    /// Commit an intermediate generation and keep the same execution decision
    /// live for its eventual terminal publication. The claim is released only
    /// after the storage owner confirms installation.
    pub fn commit_notebook_generation_continuing(
        &mut self,
        prepared: super::PreparedNotebookGeneration,
        publication: &Arc<super::PublicationDecision>,
        on_visible: impl FnOnce(Arc<super::RuntimeDurablePublicReadiness>),
    ) -> Result<super::DurablePublicOwnerPublication, SessionError> {
        self.commit_notebook_generation_with_completion(
            prepared,
            publication,
            on_visible,
            true,
            None,
        )
    }

    fn commit_notebook_generation_with_completion(
        &mut self,
        prepared: super::PreparedNotebookGeneration,
        publication: &Arc<super::PublicationDecision>,
        on_visible: impl FnOnce(Arc<super::RuntimeDurablePublicReadiness>),
        continuing: bool,
        compiler_world: Option<Arc<super::CompletedCompilerWorld>>,
    ) -> Result<super::DurablePublicOwnerPublication, SessionError> {
        if let Some(world) = &compiler_world {
            prepared.validate_compiler_world(world)?;
            world
                .cancellation
                .checkpoint()
                .map_err(tidepool_toolchain::CompileError::from)?;
            if self.compile_view_key_in(prepared.scope).as_ref() != prepared.compiler_key.as_ref() {
                return Err(SessionError::WrongPublicManifestTicket);
            }
        }
        let super::PreparedNotebookGeneration {
            owner_stamp,
            domain: issued_domain,
            database_id,
            mut staged,
            scope,
            epoch,
            snapshot,
            next,
            expected,
            source,
            compiler_key: _,
        } = prepared;
        if !owner_stamp.matches(self.admission_owner())
            || self.public_visibility_snapshot_in(scope).as_ref() != Some(&snapshot)
        {
            return Err(SessionError::WrongPublicManifestTicket);
        }
        let lib = self.lib();
        let state = lib
            .durable_graph
            .as_ref()
            .ok_or(SessionError::WrongPublicManifestTicket)?;
        if state.domain_id != issued_domain || state.store.database_id() != database_id {
            return Err(SessionError::WrongPublicManifestTicket);
        }
        if state
            .store
            .active_notebook_generation(state.domain_id, &next.owner)
            .map_err(|e| SessionError::RecoveryStore(Box::new(e)))?
            != expected
        {
            return Ok(super::durable_owner_disposition(
                super::StoreDisposition::Refused(super::StoreRefusal::StaleEpoch),
            ));
        }
        // Metadata and unrelated A publications do not invalidate prepared B.
        // Rebase its exact surface on the latest graph without compiler work.
        let current = state
            .store
            .read_domain(state.domain_id)
            .map_err(|e| SessionError::RecoveryStore(Box::new(e)))?
            .ok_or(SessionError::WrongPublicManifestTicket)?;
        if current.revision != staged.expected_revision() {
            let graph = super::recovery::load_domain_graph(state.store.clone(), state.domain_id)
                .map_err(|e| super::recovery::graph_error(&state.path, e))?;
            let (graph, context) = super::recovery_hydration::stage_public_compiler_context(
                &graph,
                &state.artifact_root,
                source.as_ref().map(|seed| &seed.context),
                None,
            )?;
            let source_root = context.as_ref().map(|context| context.root().clone());
            let mut candidate = graph.candidate();
            if expected.is_some() {
                let surface = staged
                    .graph()
                    .surface(&next.owner)
                    .map_err(|e| super::recovery::graph_error(&state.path, e))?
                    .ok_or(SessionError::WrongPublicManifestTicket)?;
                let mut surface = (*surface).clone();
                surface.context_root = source_root;
                candidate
                    .replace_surface(surface)
                    .map_err(|e| super::recovery::graph_error(&state.path, e))?;
            }
            let mut replacement = candidate
                .prepare(current.revision, current.allocation_ceiling)
                .map_err(|e| super::recovery::graph_error(&state.path, e))?;
            replacement.prepared.generation_change =
                Some(super::recovery_store::PreparedGenerationChange {
                    expected: expected.clone(),
                    next: next.clone(),
                });
            staged = replacement
                .with_compiler_context(context)
                .map_err(|e| super::recovery::graph_error(&state.path, e))?;
        }
        let store = state.store.clone();
        let domain = state.domain_id;
        let path = state.path.clone();
        let artifact_root = state.artifact_root.clone();
        let surface = staged
            .graph()
            .surface(&next.owner)
            .map_err(|e| super::recovery::graph_error(&path, e))?
            .ok_or(SessionError::WrongPublicManifestTicket)?;
        let mut scopes = lib.durable_public_scopes.clone();
        scopes.insert(next.owner.clone(), scope);
        let mut tips = lib.tips.clone();
        let tip = tips
            .entry(scope)
            .or_insert_with(|| super::ScopeDeclarationState {
                tip: snapshot.declaration_tip,
                exact_context: None,
                published_sources: Vec::new(),
                native_sources: Default::default(),
                inspection_world: Default::default(),
                initial_facades: None,
            });
        if let Some(source) = &source {
            tip.exact_context = Some(source.context.clone());
            tip.published_sources = vec![source.selection.selection().clone()];
            tip.native_sources.retain_publication(&source.selection);
        }
        self.public_visibility_epochs.try_reserve(1).map_err(|e| {
            SessionError::RecoveryManifest {
                path: self.lib().root.clone(),
                detail: e.to_string(),
            }
        })?;
        let readiness = self.prepare_durable_public_readiness(
            &next.owner,
            scope,
            self.admission_owner().epoch(),
        );
        if let Some(world) = &compiler_world {
            world
                .cancellation
                .checkpoint()
                .map_err(tidepool_toolchain::CompileError::from)?;
        }
        let Some(claim) = publication.claim_commit() else {
            return Ok(super::durable_owner_disposition(
                super::StoreDisposition::Refused(super::StoreRefusal::StaleEpoch),
            ));
        };
        let committed = loop {
            match staged.commit() {
                super::StoreDisposition::Refused(super::StoreRefusal::StaleRevision) => {
                    // StaleRevision proves this write rolled back. Errors
                    // while rebuilding are previsibility failures, so settle
                    // that claim rather than leave it falsely unconfirmed.
                    let retry = (|| -> Result<Option<super::recovery::StagedCompilerContextPublication>, SessionError> {
                        if store.active_notebook_generation(domain, &next.owner)
                            .map_err(|e| SessionError::RecoveryStore(Box::new(e)))? != expected {
                            return Ok(None);
                        }
                        let graph = super::recovery::load_domain_graph(store.clone(), domain)
                            .map_err(|e| super::recovery::graph_error(&path, e))?;
                        let revision = graph.store_revision();
                        let ceiling = graph.high_water();
                        let (graph, context) = super::recovery_hydration::stage_public_compiler_context(
                            &graph, &artifact_root, source.as_ref().map(|seed| &seed.context), None,
                        )?;
                        let source_root = context.as_ref().map(|context| context.root().clone());
                        let mut candidate = graph.candidate();
                        if expected.is_some() {
                            let mut surface = (*surface).clone();
                            surface.context_root = source_root;
                            candidate.replace_surface(surface)
                                .map_err(|e| super::recovery::graph_error(&path, e))?;
                        }
                        let mut retry = candidate.prepare(revision, ceiling)
                            .map_err(|e| super::recovery::graph_error(&path, e))?;
                        retry.prepared.generation_change = Some(super::recovery_store::PreparedGenerationChange {
                            expected: expected.clone(), next: next.clone(),
                        });
                        Ok(Some(retry.with_compiler_context(context)
                            .map_err(|e| super::recovery::graph_error(&path, e))?))
                    })();
                    match retry {
                        Ok(Some(retry)) => staged = retry,
                        Ok(None) => {
                            break super::StoreDisposition::Refused(super::StoreRefusal::StaleEpoch)
                        }
                        Err(error) => {
                            claim.before_rename_failure();
                            return Err(error);
                        }
                    }
                }
                outcome => break outcome,
            }
        };
        let mut cancellation_pending = None;
        let outcome = match committed {
            super::StoreDisposition::Committed((graph, receipt)) => {
                let lib = self.lib_mut();
                lib.install_committed_recovery_graph(graph, receipt.state().clone());
                lib.durable_public_scopes = scopes;
                lib.tips = tips;
                self.public_visibility_epochs.insert(scope, epoch);
                if let Some(world) = compiler_world {
                    self.lib_mut()
                        .tips
                        .get_mut(&scope)
                        .expect("committed notebook scope")
                        .inspection_world
                        .install(world.association.clone());
                }
                on_visible(readiness.clone());
                match receipt.installed_blocking() {
                    Ok(context) => {
                        if let Some(context) = context {
                            self.lib_mut()
                                .tips
                                .get_mut(&scope)
                                .expect("installed notebook scope")
                                .exact_context = Some(context);
                        }
                        if continuing {
                            cancellation_pending = Some(claim.published_continuing());
                        } else {
                            claim.published();
                        }
                        super::StoreDisposition::Committed(readiness)
                    }
                    Err(error) => super::StoreDisposition::RecoveryRequired(error),
                }
            }
            super::StoreDisposition::Refused(error) => {
                claim.before_rename_failure();
                super::StoreDisposition::Refused(error)
            }
            super::StoreDisposition::RecoveryRequired(error) => {
                super::StoreDisposition::RecoveryRequired(error)
            }
        };
        Ok(match (outcome, cancellation_pending) {
            (super::StoreDisposition::Committed(readiness), Some(cancellation_pending)) => {
                super::DurablePublicOwnerPublication::CommittedContinuing {
                    readiness,
                    cancellation_pending,
                }
            }
            (outcome, None) => super::durable_owner_disposition(outcome),
            (
                super::StoreDisposition::Refused(_) | super::StoreDisposition::RecoveryRequired(_),
                Some(_),
            ) => {
                unreachable!("only a confirmed intermediate commit has a continuation outcome")
            }
        })
    }
}

#[cfg(test)]
mod constructor_admission_tests {
    use super::*;
    use proptest::prelude::*;
    use tidepool_repr::execution_schema::{
        ConstructorIdentity, SymbolIdentity, TypeIdentity, TypeVersion,
    };
    use tidepool_repr::DataConId;

    #[test]
    fn installation_validates_original_metadata_before_projection_and_commits_with_code() {
        use tidepool_repr::execution_schema::{
            testing, CheckedLayout, ConstructorDecl, RuntimeRep,
        };
        let row = constructor(18361356118689931113, "RecipeRoot", 0);
        let mut wire = testing::wire_program();
        wire.constructors.push(ConstructorDecl {
            identity: row.identity.clone(),
            host_id: row.id,
            result_rep: RuntimeRep::LiftedRef,
            field_reps: vec![],
            strict_fields: vec![],
            layout: CheckedLayout {
                fields: vec![],
                alignment: 1,
                payload_size: 0,
                root_mask: vec![],
            },
            tag: row.tag,
            family_size: 1,
        });
        let prepared = testing::prepare(wire).unwrap();
        let mut session = PersistentSession::new(None, 1024);
        assert!(matches!(
            session.install_prepared(prepared.clone(), Some(&DataConTable::new())),
            Err(PreparedRuntimeError::SourceAdmission(
                crate::session::SourceAdmissionError::MissingTransaction
            ))
        ));
        let lease = session.mint_isolated_scope_with_lease().unwrap();
        crate::session::world_cell_test_support::state_source_action(
            &mut session,
            lease.original_source().clone(),
            |session| {
                assert!(matches!(
                    session.install_prepared(prepared.clone(), Some(&DataConTable::new())),
                    Err(PreparedRuntimeError::ConstructorMetadata(_))
                ));
                assert!(session.residency().is_none());
                assert!(session.session_table().is_empty());
                let mut metadata = DataConTable::new();
                metadata.insert_checked(row.clone()).unwrap();
                metadata.set_field_labels(row.id, vec!["source-label".into()]);
                let program = session.install_prepared(prepared, Some(&metadata)).unwrap();
                assert_eq!(session.session_table().get(row.id), Some(&row));
                assert_eq!(
                    session.session_table().field_labels_of(row.id).unwrap(),
                    ["source-label"]
                );
                assert!(session.prepared_mut().unwrap().unpin(program));
            },
        );
    }

    pub(super) fn constructor(id: u64, occurrence: &str, arity: u32) -> DataCon {
        DataCon {
            id: DataConId(id),
            identity: ConstructorIdentity {
                symbol: SymbolIdentity {
                    unit: "main".into(),
                    module: "Project.Work".into(),
                    namespace: "constructor".into(),
                    occurrence: occurrence.into(),
                    record_parent: None,
                },
                family: TypeIdentity {
                    symbol: SymbolIdentity {
                        unit: "main".into(),
                        module: "Project.Work".into(),
                        namespace: "type".into(),
                        occurrence: "Work".into(),
                        record_parent: None,
                    },
                    version: TypeVersion::GhcAbi([1; 16]),
                },
            },
            name: occurrence.into(),
            tag: 1,
            rep_arity: arity,
            field_bangs: vec![],
            qualified_name: Some(format!("Project.Work.{occurrence}")),
            type_name: occurrence.into(),
        }
    }

    #[test]
    fn rejected_constructor_batch_keeps_a_exact_and_does_not_poison_corrected_c() {
        let mut session = PersistentSession::new(None, 1024);
        session
            .merge_constructor_batch([constructor(2, "Stamp", 1)])
            .unwrap();
        let a = session.session_table().clone();
        // Explicit order exercises a valid prefix before the failing row.
        assert!(session
            .merge_constructor_batch([constructor(1, "N", 2), constructor(2, "Stamp", 2)])
            .is_err());
        assert_eq!(session.session_table(), &a);
        assert!(session.session_table().get(DataConId(1)).is_none());
        let mut corrected = DataConTable::new();
        corrected
            .extend_checked([constructor(1, "N", 3), constructor(2, "Stamp", 1)])
            .unwrap();
        session.merge_table(&corrected).unwrap();
        assert_eq!(
            session.session_table().get(DataConId(1)).unwrap().rep_arity,
            3
        );
        assert_eq!(
            session.session_table().get(DataConId(2)),
            a.get(DataConId(2))
        );
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(64))]
        #[test]
        fn constructor_batch_histories_match_atomic_independent_map(histories in prop::collection::vec(prop::collection::vec((0u8..8, 0u32..5), 0..8), 1..35)) {
            let mut session = PersistentSession::new(None, 1024);
            let mut accepted = BTreeMap::<u64,u32>::new();
            for rows in histories {
                let batch = rows.into_iter().map(|(id,arity)| (u64::from(id),arity)).collect::<BTreeMap<_,_>>();
                let mut table = DataConTable::new();
                for (&id,&arity) in &batch { table.insert_checked(constructor(id, &format!("C{id}"), arity)).unwrap(); }
                let valid = batch.iter().all(|(id,arity)| accepted.get(id).is_none_or(|old| old == arity));
                let before = session.session_table().clone();
                prop_assert_eq!(session.merge_table(&table).is_ok(), valid);
                if valid { accepted.extend(batch); } else { prop_assert_eq!(session.session_table(), &before); }
                prop_assert_eq!(session.session_table().len(), accepted.len());
                for (&id,&arity) in &accepted { prop_assert_eq!(session.session_table().get(DataConId(id)).unwrap().rep_arity, arity); }
            }
        }
    }
}
