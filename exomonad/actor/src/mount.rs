use std::path::{Path, PathBuf};

use tidepool_codegen::scope::ScopeId;
use tidepool_codegen::suspension::RealmId;
use tidepool_effect::dispatch::DispatchEffect;
use tidepool_effect::{EffectRunPolicy, LivePayloadPolicy};
use tidepool_repr::{Generation, PrincipalId, SessionId, SessionModule};
use tidepool_runtime::session::{
    MaterializedFacade, OutputSink, ResidentError, ResidentSession, RuntimeCompileInputs,
    SessionCompileView, SessionRunContext, SourceImports,
};

use crate::ActorRef;

/// Immutable location of one actor incarnation in the resident Haskell
/// machine. The actor owns this mapping; callers select an actor, not an
/// independently assembled set of scopes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ActorPlacement {
    pub session: SessionId,
    pub resource_scope: RealmId,
    pub lexical_scope: ScopeId,
}

/// Exact model-visible declaration imports for one actor incarnation.
///
/// Selected context accepts only materialized exact-export facades. Inherited
/// context retains its original runtime-issued lexical lease instead of adding
/// a new import of the invoking private declaration module.
#[derive(Debug, Clone, Default)]
pub struct ActorSourceImports {
    imports: SourceImports,
    inherited_scope: Option<std::sync::Arc<InheritedScopeCapture>>,
    selected_facades: Option<std::sync::Arc<SelectedFacadeCapture>>,
    request_facades: Option<std::sync::Arc<[MaterializedFacade]>>,
}

#[derive(Debug)]
struct SelectedFacadeCapture {
    facades: parking_lot::Mutex<Option<Vec<MaterializedFacade>>>,
}

#[derive(Debug)]
struct InheritedScopeCapture {
    lease: parking_lot::Mutex<
        Option<std::sync::Arc<tidepool_runtime::session::RuntimeLexicalScopeLease>>,
    >,
}

impl PartialEq for ActorSourceImports {
    fn eq(&self, other: &Self) -> bool {
        match (&self.request_facades, &other.request_facades) {
            (Some(left), Some(right)) if !std::sync::Arc::ptr_eq(left, right) => return false,
            (None, Some(_)) | (Some(_), None) => return false,
            _ => {}
        }
        self.imports == other.imports
            && match (&self.inherited_scope, &other.inherited_scope) {
                (Some(left), Some(right)) => std::sync::Arc::ptr_eq(left, right),
                (None, None) => true,
                _ => false,
            }
            && match (&self.selected_facades, &other.selected_facades) {
                (Some(left), Some(right)) => std::sync::Arc::ptr_eq(left, right),
                (None, None) => true,
                _ => false,
            }
    }
}
impl Eq for ActorSourceImports {}

/// Complete immutable facts required by a source-backed actor generation.
#[derive(Clone)]
pub struct SourceGenerationEvidence {
    pub reference: tidepool_runtime::session::GenerationArtifactReference,
    pub configuration_digest: [u8; 32],
}

#[derive(Debug, Clone, thiserror::Error)]
pub enum SourceInspectionError {
    #[error("source unavailable: {0}")]
    Unavailable(String),
    #[error("source unreadable: {0}")]
    Unreadable(String),
}

/// A source graph retained by the configured host source owner.
///
/// Implementations retain the actual run or capture guard. These observations
/// describe the immutable graph; they are not compiler byte or negative-input
/// witnesses. Only the configured `ActorSourceLayers` implementation issues
/// this authority at its source admission boundary through its private issuer.
pub trait RetainedSourceLayer: Send + Sync {
    fn identities(&self) -> &[String];
    fn include_paths(&self) -> &[PathBuf];

    /// Compiler originals acquired with this source graph. An owner with no
    /// catalog returns `Acquired(None)` rather than consulting ambient state.

    /// Complete ordered manifests acquired by the immutable source owner.
    /// Unprepared/developer owners may omit them and retain fresh inspection.
    fn source_manifests(&self) -> Option<&[tidepool_toolchain::cache::SourceRootManifest]> {
        None
    }

    /// Capture immutable compiler source bytes from this retained owner.
    /// An unsupported owner cannot provide a compiler world.
    fn capture_compiler_sources(
        &self,
    ) -> Result<
        Option<std::sync::Arc<tidepool_toolchain::compiler_world::CapturedCompilerSources>>,
        SourceInspectionError,
    > {
        Ok(None)
    }

    fn prepared_entries(&self) -> Option<&SourceEntryStorage> {
        None
    }

    fn generation_evidence(&self) -> Option<&SourceGenerationEvidence> {
        None
    }

    /// Borrowed identity of this immutable source revision, not source authority.
    fn source_revision_identity(&self) -> Option<&str> {
        None
    }
}

/// Retained storage selected by the source owner. A recipe key is only a
/// location: complete original compiler custody is required when loading it.
#[derive(Clone, Debug)]
pub enum SourceEntryStorage {
    FreshCompilation {
        directory: PathBuf,
        preparation: uuid::Uuid,
    },
    CompletedOriginal {
        directory: PathBuf,
        selections: std::collections::BTreeMap<String, uuid::Uuid>,
    },
}

impl SourceEntryStorage {
    #[must_use]
    pub fn directory(&self) -> &Path {
        match self {
            Self::FreshCompilation { directory, .. }
            | Self::CompletedOriginal { directory, .. } => directory,
        }
    }
}

/// Issuing authority belonging to one configured host source service.
/// Cloning shares that issuer; constructing another issuer never authorizes
/// the first service's capsules, even when observations and digests match.
#[derive(Clone, Debug)]
pub struct SourceLayerIssuer(std::sync::Arc<uuid::Uuid>);

impl Default for SourceLayerIssuer {
    fn default() -> Self {
        Self(std::sync::Arc::new(uuid::Uuid::new_v4()))
    }
}

impl SourceLayerIssuer {
    /// Issue from the actual retained source owner, never from its descriptor.
    #[must_use]
    pub fn issue(&self, owner: std::sync::Arc<dyn RetainedSourceLayer>) -> CheckpointSourceLayer {
        CheckpointSourceLayer {
            retained: Some(std::sync::Arc::new(RetainedCheckpointSource {
                issuer: self.0.clone(),
                identities: owner.identities().to_vec(),
                include_paths: owner.include_paths().to_vec(),
                _owner: owner,
            })),
        }
    }

    #[must_use]
    pub fn owns(&self, source: &CheckpointSourceLayer) -> bool {
        source
            .retained
            .as_ref()
            .is_some_and(|source| std::sync::Arc::ptr_eq(&self.0, &source.issuer))
    }
}

/// Host-issued immutable source authority for a captured context. Clones share
/// the original owner rather than minting authority from observed paths.
/// An empty default carries no source ownership.
///
/// ```compile_fail
/// let mut source = exomonad_actor::CheckpointSourceLayer::default();
/// source.include_paths = vec![std::path::PathBuf::from("unowned")];
/// ```
#[derive(Clone, Default)]
pub struct CheckpointSourceLayer {
    retained: Option<std::sync::Arc<RetainedCheckpointSource>>,
}

struct RetainedCheckpointSource {
    _owner: std::sync::Arc<dyn RetainedSourceLayer>,
    issuer: std::sync::Arc<uuid::Uuid>,
    identities: Vec<String>,
    include_paths: Vec<PathBuf>,
}

impl CheckpointSourceLayer {
    #[must_use]
    pub fn identities(&self) -> &[String] {
        self.retained
            .as_ref()
            .map_or(&[], |source| &source.identities)
    }

    #[must_use]
    pub fn include_paths(&self) -> &[PathBuf] {
        self.retained
            .as_ref()
            .map_or(&[], |source| &source.include_paths)
    }

    #[must_use]
    pub fn source_manifests(&self) -> Option<&[tidepool_toolchain::cache::SourceRootManifest]> {
        self.retained.as_ref()?._owner.source_manifests()
    }

    pub fn capture_compiler_sources(
        &self,
    ) -> Result<
        Option<std::sync::Arc<tidepool_toolchain::compiler_world::CapturedCompilerSources>>,
        SourceInspectionError,
    > {
        match &self.retained {
            Some(source) => source._owner.capture_compiler_sources(),
            None => Ok(None),
        }
    }

    #[must_use]
    pub fn prepared_entries(&self) -> Option<&SourceEntryStorage> {
        self.retained.as_ref()?._owner.prepared_entries()
    }

    #[must_use]
    pub fn generation_evidence(&self) -> Option<&SourceGenerationEvidence> {
        self.retained.as_ref()?._owner.generation_evidence()
    }

    /// Observe the retained revision; the configured source owner still admits use.
    #[must_use]
    pub fn source_revision_identity(&self) -> Option<&str> {
        self.retained.as_ref()?._owner.source_revision_identity()
    }

    #[must_use]
    pub fn is_owned(&self) -> bool {
        self.retained.is_some()
    }

    /// Same configured source owner and ordered revisions. Helper branches
    /// may materialize the same revision at different immutable paths.
    #[must_use]
    pub fn same_revision(&self, other: &Self) -> bool {
        match (&self.retained, &other.retained) {
            (Some(left), Some(right)) => {
                std::sync::Arc::ptr_eq(&left.issuer, &right.issuer)
                    && left.identities == right.identities
            }
            (None, None) => true,
            _ => false,
        }
    }

    /// Bind the precise owner and source selection independently of the
    /// compiler's canonical cell recipe digest.
    #[must_use]
    pub fn semantic_digest(&self) -> [u8; 32] {
        let mut digest = blake3::Hasher::new();
        let mut frame = |bytes: &[u8]| {
            digest.update(&(bytes.len() as u64).to_le_bytes());
            digest.update(bytes);
        };
        frame(b"exomonad-retained-checkpoint-source-v1");
        if let Some(source) = &self.retained {
            frame(b"owned");
            frame(source.issuer.as_bytes());
            frame(&(source.identities.len() as u64).to_le_bytes());
            for identity in &source.identities {
                frame(identity.as_bytes());
            }
            frame(&(source.include_paths.len() as u64).to_le_bytes());
            for path in &source.include_paths {
                frame(path.as_os_str().as_encoded_bytes());
            }
            if let Some(entries) = source._owner.prepared_entries() {
                frame(entries.directory().as_os_str().as_encoded_bytes());
                match entries {
                    SourceEntryStorage::FreshCompilation { preparation, .. } => {
                        frame(b"fresh-source");
                        frame(preparation.as_bytes());
                    }
                    SourceEntryStorage::CompletedOriginal { selections, .. } => {
                        frame(b"selected-original-output");
                        frame(&(selections.len() as u64).to_le_bytes());
                        for (recipe, original) in selections {
                            frame(recipe.as_bytes());
                            frame(original.as_bytes());
                        }
                    }
                }
            }
        } else {
            frame(b"unowned-empty");
        }
        *digest.finalize().as_bytes()
    }
}

impl std::fmt::Debug for CheckpointSourceLayer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CheckpointSourceLayer")
            .field("owned", &self.is_owned())
            .field("identities", &self.identities())
            .field("include_paths", &self.include_paths())
            .finish()
    }
}

impl PartialEq for CheckpointSourceLayer {
    fn eq(&self, other: &Self) -> bool {
        self.same_revision(other) && self.include_paths() == other.include_paths()
    }
}
impl Eq for CheckpointSourceLayer {}

impl ActorSourceImports {
    #[must_use]
    pub fn from_exact_facades<'a>(
        facades: impl IntoIterator<Item = &'a MaterializedFacade>,
    ) -> Self {
        let facades: Vec<_> = facades.into_iter().collect();
        Self {
            imports: SourceImports::from_specs(facades.iter().map(|facade| facade.module_name())),
            inherited_scope: None,
            request_facades: None,
            selected_facades: (!facades.is_empty()).then(|| {
                std::sync::Arc::new(SelectedFacadeCapture {
                    facades: parking_lot::Mutex::new(Some(facades.into_iter().cloned().collect())),
                })
            }),
        }
    }

    pub(crate) fn from_inherited_scope(
        scope: std::sync::Arc<tidepool_runtime::session::RuntimeLexicalScopeLease>,
    ) -> Self {
        Self {
            imports: SourceImports::default(),
            inherited_scope: Some(std::sync::Arc::new(InheritedScopeCapture {
                lease: parking_lot::Mutex::new(Some(scope)),
            })),
            selected_facades: None,
            request_facades: None,
        }
    }

    pub(crate) fn inherited_scope(
        &self,
    ) -> Result<
        Option<std::sync::Arc<tidepool_runtime::session::RuntimeLexicalScopeLease>>,
        ActorCompileViewError,
    > {
        self.inherited_scope
            .as_ref()
            .map(|capture| {
                capture
                    .lease
                    .lock()
                    .clone()
                    .ok_or(ActorCompileViewError::ReleasedInheritedScope)
            })
            .transpose()
    }

    /// Descriptor and directory observations share this slot, so retained
    /// terminal metadata cannot keep the actor's capture alive.
    pub(crate) fn release_capture(&self) {
        if let Some(capture) = &self.inherited_scope {
            capture.lease.lock().take();
        }
        if let Some(capture) = &self.selected_facades {
            capture.facades.lock().take();
        }
    }

    pub(crate) fn declaration_projections(
        &self,
    ) -> Result<
        Vec<std::sync::Arc<tidepool_runtime::session::CertifiedDeclarationProjection>>,
        ActorCompileViewError,
    > {
        Ok(self
            .exact_facades()?
            .iter()
            .map(|facade| facade.projection().clone())
            .collect())
    }

    /// Successfully acquired immutable custody survives release of this slot.
    /// A child must retain it in its own capture slot, not clone this owner.
    pub(crate) fn exact_facades(&self) -> Result<Vec<MaterializedFacade>, ActorCompileViewError> {
        let mut facades = self.initial_facades()?;
        facades.extend_from_slice(self.request_facades());
        Ok(facades)
    }

    fn request_facades(&self) -> &[MaterializedFacade] {
        self.request_facades.as_deref().unwrap_or_default()
    }

    pub(crate) fn for_request(&mut self, facades: Option<std::sync::Arc<[MaterializedFacade]>>) {
        self.request_facades = facades;
    }

    pub(crate) fn initial_facades(&self) -> Result<Vec<MaterializedFacade>, ActorCompileViewError> {
        let Some(capture) = &self.selected_facades else {
            return Ok(Vec::new());
        };
        capture
            .facades
            .lock()
            .as_ref()
            .cloned()
            .ok_or(ActorCompileViewError::ReleasedDeclarationCapture)
    }
}

/// Read-only inspection of an owner-issued immutable source graph.
///
/// Implementations authenticate the exact capsule with its issuing owner. They
/// must not replace missing, foreign or stale evidence with a live source head.
/// Reads may perform blocking filesystem IO and preserve unavailable versus
/// unreadable failures. Dropping a caller does not cancel an in-progress read
/// or grant publication, binding, recovery or reload authority.
pub trait SourceInspection: Send + Sync {
    /// Inspect exactly the issued immutable graph, without selecting a live head.
    fn read_from(
        &self,
        _source: &CheckpointSourceLayer,
        _module: &str,
    ) -> Result<(String, String), SourceInspectionError> {
        Err(SourceInspectionError::Unavailable(
            "issued source inspection is unavailable".into(),
        ))
    }

    /// Locate a module in this issued graph without consulting draft paths or
    /// reading its body. A returned revision supports `readSourceModule`.
    fn locate_module(
        &self,
        _source: &CheckpointSourceLayer,
        _module: &str,
    ) -> Result<Option<String>, SourceInspectionError> {
        Ok(None)
    }

    fn revision(
        &self,
        _source: &CheckpointSourceLayer,
    ) -> Result<tidepool_bridge_effects::SrRevision, SourceInspectionError> {
        Err(SourceInspectionError::Unavailable(
            "issued source revision is unavailable".into(),
        ))
    }

    /// Compare the authenticated supplied graph (`active`) with independently
    /// sampled current workspace state (`disk`), without issuing a selection.
    /// This is not an atomic combined snapshot or a freshness guarantee.
    fn observe(
        &self,
        _source: &CheckpointSourceLayer,
    ) -> Result<tidepool_bridge_effects::SrStatus, SourceInspectionError> {
        Err(SourceInspectionError::Unavailable(
            "issued source status is unavailable".into(),
        ))
    }
}

/// The source inspection dependency required by read-only consumers.
pub trait HasSourceInspection {
    type SourceInspection: SourceInspection + ?Sized;
    fn source_inspection(&self) -> &Self::SourceInspection;
}

/// Cheap, read-only service view of the existing source owner.
/// Clones retain the same owner; they issue no source capsules or revisions.
#[derive(Clone)]
pub struct SourceInspectionServices {
    inspection: std::sync::Arc<dyn SourceInspection>,
}

impl SourceInspectionServices {
    pub fn new(inspection: std::sync::Arc<dyn SourceInspection>) -> Self {
        Self { inspection }
    }
    pub fn from_source_layers(layers: ActorSourceLayerResolver) -> Self {
        layers.inspection_services()
    }
}

impl HasSourceInspection for SourceInspectionServices {
    type SourceInspection = dyn SourceInspection;
    fn source_inspection(&self) -> &Self::SourceInspection {
        self.inspection.as_ref()
    }
}

/// How a host installs branch-local helper source for an actor at launch.
///
/// One implementation per host, supplied by the composition root that owns the
/// run's source. The actor engine asks once, while the actor is being
/// constructed, for its private helper include roots. The hosted run tooling
/// remains in the shared graph; a checkout's historical package is not
/// included automatically.
pub trait ActorSourceLayers: Send + Sync {
    /// Attenuate the existing owner to its read-only inspection service.
    fn inspection_services(self: std::sync::Arc<Self>) -> SourceInspectionServices;
    /// Freeze the published toolset source graph independently of notebook helpers.
    /// The source owner must return direct immutable revision paths.
    fn freeze_toolset_layer(&self, _actor: PrincipalId) -> Result<CheckpointSourceLayer, String> {
        Ok(CheckpointSourceLayer::default())
    }

    /// Select the run toolset from an already admitted immutable source graph.
    fn toolset_layer_from(
        &self,
        source: &CheckpointSourceLayer,
    ) -> Result<CheckpointSourceLayer, String> {
        self.validate_source_authority(source)?;
        if source.is_owned() {
            Err("source owner does not expose its published toolset graph".into())
        } else {
            Ok(CheckpointSourceLayer::default())
        }
    }

    /// Admit an uncovered installer specialization for an already admitted
    /// immutable source graph. Optional prepared coverage is not a role grant.
    /// A selected original that fails validation must never reach this method.
    fn fresh_toolset_layer_from(
        &self,
        source: &CheckpointSourceLayer,
    ) -> Result<CheckpointSourceLayer, String> {
        self.validate_source_authority(source)?;
        Err("source owner did not admit fresh installer compilation".into())
    }

    /// Validate opaque source ownership at cell/checkpoint admission. A host
    /// that issues no source authority can admit only the empty default.
    fn validate_source_authority(&self, source: &CheckpointSourceLayer) -> Result<(), String> {
        if source.is_owned() {
            Err("host did not issue this source authority".into())
        } else {
            Ok(())
        }
    }

    fn freeze_checkpoint_layer(
        &self,
        _issuer: PrincipalId,
    ) -> Result<CheckpointSourceLayer, String> {
        Ok(CheckpointSourceLayer::default())
    }

    fn admit_checkpoint_layer(
        &self,
        checkpoint: &CheckpointSourceLayer,
        _creator: PrincipalId,
        helper_branch: &str,
    ) -> Result<Vec<PathBuf>, String> {
        self.validate_source_authority(checkpoint)?;
        let selected = self.layer_include_for(helper_branch)?;
        if checkpoint.identities().is_empty() && selected.is_empty() {
            Ok(selected)
        } else {
            Err("host cannot admit checkpoint source without owned immutable revisions".into())
        }
    }

    /// Reuse an already admitted source capsule after the creator advances.
    /// Authentication belongs to the issuing host; current draft equality is
    /// not admission authority for this retained immutable graph.
    fn admit_retained_layer(&self, source: &CheckpointSourceLayer) -> Result<Vec<PathBuf>, String> {
        self.validate_source_authority(source)?;
        Ok(source.include_paths().to_vec())
    }

    fn bind_checkpoint_for(
        &self,
        actor: PrincipalId,
        _helper_branch: &str,
        checkpoint: &CheckpointSourceLayer,
    ) -> Result<(), String> {
        let _ = actor;
        self.validate_source_authority(checkpoint)
    }
    /// Retain the creator's already selected helper source without capturing
    /// bytes, copying drafts, or publishing a new generation for a spawn.
    fn retain_helpers(&self, _creator: PrincipalId) -> Result<String, String> {
        Ok(String::new())
    }

    /// Mutable helper publication selected explicitly by source ownership.
    fn layer_include_for(&self, _helper_source: &str) -> Result<Vec<PathBuf>, String> {
        Ok(Vec::new())
    }

    fn bind_for(&self, _actor: PrincipalId, _helper_source: &str) {}

    fn restore_source(
        &self,
        _reference: &tidepool_runtime::session::GenerationArtifactReference,
    ) -> Result<CheckpointSourceLayer, String> {
        Err("source recovery is unavailable".into())
    }

    fn restore_source_with_acquisition(
        &self,
        _reference: &tidepool_runtime::session::GenerationArtifactReference,
        _acquisition: &crate::ToolsetAcquisition,
    ) -> Result<CheckpointSourceLayer, SourceInspectionError> {
        Err(SourceInspectionError::Unavailable(
            "completed source recovery is unavailable".into(),
        ))
    }

    /// Capture an immutable candidate relative to the actor-issued generation.
    fn stage_reload(
        self: std::sync::Arc<Self>,
        actor: PrincipalId,
        expected: &CheckpointSourceLayer,
        also_check: &[String],
    ) -> Result<Box<dyn StagedActorSourceReload>, SourceLayerReload>;
}

/// A source-owner candidate retaining its original expected active revision.
/// Its capsule contains direct immutable paths and the same retained source
/// ownership used by ordinary installer admission.
pub trait StagedActorSourceReload: Send + Sync {
    fn source(&self) -> &CheckpointSourceLayer;
    fn evidence(&self) -> &SourceGenerationEvidence;
    fn previous_revision(&self) -> &tidepool_bridge_effects::SrRevision;
    fn candidate_revision(&self) -> &tidepool_bridge_effects::SrRevision;
    fn changed_modules(&self) -> &[String];
    fn source_reference(&self) -> &tidepool_runtime::session::GenerationArtifactReference {
        &self.evidence().reference
    }
    fn validation_imports(&self) -> &tidepool_runtime::session::SourceImports;
    fn prompt_snapshot(&self) -> &tidepool_runtime::session::ComposedPromptSnapshot;
    fn configuration_digest(&self) -> [u8; 32] {
        self.evidence().configuration_digest
    }
}

/// What publishing one actor's own layer did, as the actor engine needs to
/// read it: enough to decide whether to recompile a spec, and enough to put in
/// a receipt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SourceLayerReload {
    /// The roots still hold the active revision's content. Nothing was
    /// rebuilt and nothing was republished.
    Unchanged { revision: String },
    /// A new revision is live for this actor's later compiles.
    Published {
        previous: String,
        revision: String,
        changed: Vec<String>,
    },
    /// The affected module graph did not typecheck. The previous revision is
    /// still active and the edited files are untouched on disk.
    Rejected {
        active: String,
        rejected: String,
        diagnostics: String,
    },
    /// Cancellation won before the checked candidate became visible.
    Cancelled,
    /// The new revision is visible but durable confirmation failed. Retain the
    /// native commit claim as unconfirmed rather than retrying publication.
    PublicationUnconfirmed {
        revision: String,
        diagnostics: String,
    },
    /// This actor has no layer of its own to publish into.
    Unavailable(String),
}

/// The installed [`ActorSourceLayers`], shared by every actor in one forest.
pub type ActorSourceLayerResolver = std::sync::Arc<dyn ActorSourceLayers>;

/// Source roots selected by the issuing owner. Complete graphs never fall
/// back to mutable deployment roots.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActorSourceRoots {
    Deployment(std::sync::Arc<[PathBuf]>),
    Complete(CheckpointSourceLayer),
}

impl ActorSourceRoots {
    pub fn paths(&self) -> &[PathBuf] {
        match self {
            Self::Deployment(paths) => paths,
            Self::Complete(source) => source.include_paths(),
        }
    }
    pub(crate) fn include_paths(&self, base: &[PathBuf]) -> Vec<PathBuf> {
        let mut roots = self.paths().to_vec();
        if matches!(self, Self::Deployment(_)) {
            roots.extend_from_slice(base);
        }
        roots
    }
    pub fn is_empty(&self) -> bool {
        self.paths().is_empty()
    }
    pub fn to_vec(&self) -> Vec<PathBuf> {
        self.paths().to_vec()
    }
}
impl AsRef<[PathBuf]> for ActorSourceRoots {
    fn as_ref(&self) -> &[PathBuf] {
        self.paths()
    }
}
impl From<Vec<PathBuf>> for ActorSourceRoots {
    fn from(paths: Vec<PathBuf>) -> Self {
        Self::Deployment(paths.into())
    }
}

/// An actor's exact, owned source-side compilation snapshot.
///
/// Construction validates the session and lexical scope against the actor
/// context before pairing them with the actor's explicit facade imports. A
/// compiler can therefore consume this value without separately carrying an
/// ambient session view or caller-selected import set.
#[derive(Debug, Clone)]
pub struct ActorCompileView {
    session: SessionCompileView,
    external: SourceImports,
    source_layer: ActorSourceRoots,
    compile_inputs: RuntimeCompileInputs,
}

impl ActorCompileView {
    pub(crate) fn compile_inputs(&self) -> &RuntimeCompileInputs {
        &self.compile_inputs
    }

    /// Add trusted imports supplied by the hosted workbench itself. These are
    /// source vocabulary, not ambient lexical ancestry.
    pub(crate) fn with_workbench_imports(mut self, imports: &SourceImports) -> Self {
        self.external.extend(imports);
        self
    }

    pub fn exact_compile_context(
        &self,
    ) -> Option<std::sync::Arc<tidepool_toolchain::declaration_join::ExactCompileContext>> {
        self.session.exact_compile_context()
    }

    /// Exact external, declaration, and live-value imports for a turn template.
    #[must_use]
    pub fn turn_imports(&self) -> String {
        self.session.turn_imports(&self.external)
    }

    #[must_use]
    pub(crate) fn shadow_preamble(&self, preamble: &str) -> String {
        self.session.shadow_preamble(preamble)
    }

    /// Exact non-session imports needed when persisting a declaration. This
    /// includes configured vocabulary and compiler-derived type dependencies,
    /// but excludes generated declaration/value modules used to carry state.
    #[must_use]
    pub fn workbench_imports(&self) -> SourceImports {
        self.session.workbench_imports(&self.external)
    }

    /// This actor's helper layer, then the deployment-wide roots, then the
    /// session's module tree.
    ///
    /// The helper layer leads because GHC takes the first root that provides a
    /// module. The host limits helpers to the reserved namespace, so checkout
    /// tooling cannot shadow the run's graph.
    #[must_use]
    pub fn include_paths(&self, base: &[PathBuf]) -> Vec<PathBuf> {
        self.session
            .include_paths(&self.source_layer.include_paths(base))
    }

    #[must_use]
    pub fn session_root(&self) -> &Path {
        self.session.session_root()
    }

    pub(crate) fn session_view(&self) -> &SessionCompileView {
        &self.session
    }

    pub(crate) fn exact_declaration_context(
        &self,
    ) -> Option<&std::sync::Arc<tidepool_toolchain::declaration_join::ExactDeclarationContext>>
    {
        self.session.exact_declaration_context()
    }

    /// This view's session incarnation identity, forwarded to a spawned
    /// compile so its worker-side memo can retain `Tidepool.Session.*`
    /// entries across transactions within this incarnation.
    #[must_use]
    pub fn session_id(&self) -> tidepool_repr::SessionId {
        self.session.session()
    }

    #[must_use]
    pub fn injected_module_names(&self) -> Vec<String> {
        self.session.injected_module_names()
    }

    /// Names of the injected value modules this actor's turn can reach: the
    /// part of the injected set that compiler evidence depends on.
    #[must_use]
    pub(crate) fn reachable_module_names(&self) -> Vec<String> {
        self.session
            .reachable_values()
            .iter()
            .map(tidepool_repr::SessionModule::module_name)
            .collect()
    }

    #[must_use]
    pub fn next_value_generation(&self) -> Generation {
        self.session.next_value_generation()
    }

    /// Whether a split compile made against `compiled_against` may still be
    /// installed now that the session presents this view. A split compile
    /// takes a view, releases its checkout, compiles off-checkout, then
    /// re-derives a fresh view on re-checkout; a `false` here means a scope
    /// this compile reads changed what the cell imports, or a value module the
    /// cell could reach is no longer live, and the compiled result must not
    /// be installed. Other actors' binds and releases do not count, and
    /// neither does `next_value_generation` alone moving on
    /// ([`tidepool_runtime::session::SessionCompileView::is_current_for`]).
    #[must_use]
    pub fn is_current_for(&self, compiled_against: &Self) -> bool {
        self.session.is_current_for(&compiled_against.session)
    }

    /// Opaque identity for compiler evidence produced against this exact
    /// immutable source/import/session snapshot.
    #[must_use]
    pub(crate) fn evidence_key(&self) -> String {
        fn field(hasher: &mut blake3::Hasher, bytes: &[u8]) {
            hasher.update(&(bytes.len() as u64).to_le_bytes());
            hasher.update(bytes);
        }
        let mut hasher = blake3::Hasher::new();
        match self.exact_declaration_context() {
            Some(context) => {
                field(&mut hasher, &[1]);
                field(&mut hasher, &context.semantic_sha256());
            }
            None => field(&mut hasher, &[0]),
        }
        if let Some(context) = self.exact_compile_context() {
            if let Some(annotations) = context.request_annotations() {
                field(&mut hasher, &annotations.request().commitment());
                field(&mut hasher, annotations.helper_recipe().as_str().as_bytes());
                field(&mut hasher, &context.declarations().semantic_sha256());
            }
        }
        field(&mut hasher, &self.session.session().0.to_le_bytes());
        field(&mut hasher, &self.session.lexical_scope().0.to_le_bytes());
        field(
            &mut hasher,
            self.session.session_root().as_os_str().as_encoded_bytes(),
        );
        field(
            &mut hasher,
            self.session.persistent_imports().template_text().as_bytes(),
        );
        field(&mut hasher, self.external.template_text().as_bytes());
        field(
            &mut hasher,
            &self.session.next_value_generation().0.to_le_bytes(),
        );
        for module in self
            .session
            .library()
            .into_iter()
            .chain(self.session.visible_values().iter().copied())
            .chain(self.session.reachable_values().iter().copied())
        {
            field(&mut hasher, module.module_name().as_bytes());
        }
        field(
            &mut hasher,
            match &self.source_layer {
                ActorSourceRoots::Deployment(_) => b"deployment",
                ActorSourceRoots::Complete(_) => b"complete",
            },
        );
        for path in self.source_layer.paths().iter() {
            field(&mut hasher, path.as_os_str().as_encoded_bytes());
        }
        hasher.finalize().to_hex().to_string()
    }

    /// The declaration module this view currently imports unqualified for
    /// this scope (`None` before the first declaration ever lands). Needed to
    /// name the exact "current" generation a same-cell redeclaration retry
    /// must hide from — see `resident_workbench::prepare_cell`.
    #[must_use]
    pub fn library(&self) -> Option<SessionModule> {
        self.session.library()
    }

    #[must_use]
    pub(crate) fn with_staged_library(
        mut self,
        module: tidepool_repr::SessionModule,
        declared: &[tidepool_runtime::session::ExportItem],
    ) -> Self {
        self.session = self.session.with_staged_library(module, declared);
        self
    }

    #[must_use]
    pub(crate) fn with_staged_values(
        mut self,
        module: tidepool_repr::SessionModule,
        names: impl IntoIterator<Item = String>,
    ) -> Self {
        self.session = self.session.with_staged_values(module, names);
        self
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ActorCompileViewError {
    #[error(transparent)]
    SourceAdmission(
        #[from] crate::resident_workbench::generation_admission::GenerationAdmissionError,
    ),
    #[error("actor inherited declaration capture has been released")]
    ReleasedInheritedScope,
    #[error("actor selected declaration capture has been released")]
    ReleasedDeclarationCapture,
    #[error(transparent)]
    CompileInputs(#[from] tidepool_runtime::CompileError),
    #[error("inspection source identity is unobserved for this actor view")]
    UnobservedSourceIdentity,
    #[error("nonempty actor helper source requires an owned source capsule")]
    UnownedSourceLayer,
    #[error("actor source view belongs to session {actual:?}, expected {expected:?}")]
    WrongSession {
        expected: SessionId,
        actual: SessionId,
    },
    #[error("actor source view belongs to lexical scope {actual:?}, expected {expected:?}")]
    WrongLexicalScope { expected: ScopeId, actual: ScopeId },
}

/// Actor-owned portion of a resident machine mount. Machine checkout remains
/// in `tidepool-runtime`; this value prevents scope and authority selection
/// from drifting apart at the actor boundary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActorSessionContext {
    pub(crate) source_dependency: crate::resident_workbench::generation_admission::SourceDependency,
    pub(crate) bootstrap_source:
        Option<crate::resident_workbench::generation_admission::BootstrapSourceSelection>,
    pub actor: ActorRef,
    pub placement: ActorPlacement,
    pub effect_policy: EffectRunPolicy,
    pub live_payload: LivePayloadPolicy,
    pub source_imports: ActorSourceImports,
    pub haskell_effects_alias: tidepool_runtime::session::HaskellTypeSource,
    /// Exact fixed conversation identity and explicitly selected admitted effort.
    pub current_model: Option<(crate::AdmittedModelIdentity, crate::Reasoning)>,
    /// Helper include roots this actor alone compiles against, ahead of every
    /// shared root. Fixed
    /// when the actor is constructed; there is no setter, because an actor's
    /// search path must not move under a cell that is already compiling.
    pub source_layer: ActorSourceRoots,
}

impl ActorSessionContext {
    pub(crate) fn source_dependency(
        &self,
    ) -> &crate::resident_workbench::generation_admission::SourceDependency {
        &self.source_dependency
    }
    pub(crate) fn claim_child_source(
        &self,
    ) -> Result<
        (
            crate::resident_workbench::generation_admission::SourceClaim,
            crate::resident_workbench::generation_admission::SourcePrerequisite,
        ),
        crate::resident_workbench::generation_admission::GenerationAdmissionError,
    > {
        self.source_dependency
            .claim_child_prerequisite(self.bootstrap_source.as_ref())
    }

    /// Select the immutable revision paths captured for an issued workbench
    /// request. Actor authority and lexical placement remain unchanged.
    pub(crate) fn with_issued_source(
        mut self,
        source: &CheckpointSourceLayer,
    ) -> Result<Self, ActorCompileViewError> {
        self.bootstrap_source = None;
        if !source.is_owned() && !self.source_layer.is_empty() {
            return Err(ActorCompileViewError::UnownedSourceLayer);
        }
        if source.is_owned() {
            self.source_layer = if source.generation_evidence().is_some() {
                ActorSourceRoots::Complete(source.clone())
            } else {
                ActorSourceRoots::Deployment(source.include_paths().to_vec().into())
            };
        }
        Ok(self)
    }

    #[must_use]
    pub fn run_context(&self) -> SessionRunContext {
        SessionRunContext::new(
            self.placement.resource_scope,
            self.placement.lexical_scope,
            PrincipalId::from(self.actor),
        )
    }

    /// Bind an immutable session snapshot to this actor's exact import
    /// membrane. A parent, sibling, or foreign-session view is rejected before
    /// any source is rendered.
    pub fn compile_view(
        &self,
        session: SessionCompileView,
    ) -> Result<ActorCompileView, ActorCompileViewError> {
        let inputs =
            RuntimeCompileInputs::new(None, self.source_imports.declaration_projections()?)?;
        self.compile_view_with_inputs(session, inputs)
    }

    pub(crate) fn selected_source_imports(&self) -> SourceImports {
        let mut imports = self
            .haskell_effects_alias
            .source_imports(&self.source_imports.imports);
        imports.extend(&SourceImports::from_specs(
            self.source_imports
                .request_facades()
                .iter()
                .map(MaterializedFacade::module_name),
        ));
        imports
    }

    /// Installed facade projections already have a direct import in the
    /// notebook. Preserve aliases and request additions.
    pub(crate) fn world_cell_imports(
        &self,
        workbench: &SourceImports,
    ) -> Result<SourceImports, ActorCompileViewError> {
        let initial = self.source_imports.initial_facades()?;
        let mut imports = self.selected_source_imports();
        imports.extend(workbench);
        if initial.is_empty() {
            return Ok(imports);
        }
        let installed = initial
            .iter()
            .map(MaterializedFacade::module_name)
            .collect::<std::collections::BTreeSet<_>>();
        Ok(SourceImports::from_specs(
            imports
                .specs()
                .iter()
                .filter(|spec| !installed.contains(spec.as_str())),
        ))
    }

    pub(crate) fn compile_view_with_inputs(
        &self,
        session: SessionCompileView,
        inputs: RuntimeCompileInputs,
    ) -> Result<ActorCompileView, ActorCompileViewError> {
        if session.session() != self.placement.session {
            return Err(ActorCompileViewError::WrongSession {
                expected: self.placement.session,
                actual: session.session(),
            });
        }
        if session.lexical_scope() != self.placement.lexical_scope {
            return Err(ActorCompileViewError::WrongLexicalScope {
                expected: self.placement.lexical_scope,
                actual: session.lexical_scope(),
            });
        }
        let session = session.with_compile_inputs(&inputs)?;
        Ok(ActorCompileView {
            session,
            external: self.selected_source_imports(),
            source_layer: self.source_layer.clone(),
            compile_inputs: inputs,
        })
    }
}

/// What retiring one placement released: the parked-frame half from closing
/// its runtime resource scope plus the binding-store half from retiring its lexical
/// scope. Mirrors the union of `ResidentSession::close_realm`'s
/// `(frames, handles)` pair and `ResidentSession::retire_scope`'s
/// `ScopeRetirement`; an engine with no lexical-scope frames of its own (the
/// prepared-STG engine) reports `0` for `scope_roots` rather than inventing a
/// value.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PlacementRetirement {
    /// Parked continuation frames dropped when the runtime resource scope closes.
    pub frames: usize,
    /// Value handles/roots released when the runtime resource scope closes.
    pub handles: usize,
    /// Import leases released when the runtime resource scope closes.
    pub leases: usize,
    /// Persistent GC roots released by retiring the lexical scope.
    pub scope_roots: usize,
}

/// Narrow target seam used to mount the real resident session without moving
/// machine ownership into actor-local code.
pub trait ActorRunTarget {
    type Error;

    /// The registry hole type this machine parks a suspended continuation
    /// under (the `SessionRegistry`'s checkout-index value type).
    type Hole: Clone + PartialEq + std::fmt::Debug;

    fn install_actor_execution(
        &mut self,
        context: SessionRunContext,
        effect_policy: EffectRunPolicy,
        live_payload: LivePayloadPolicy,
    ) -> Result<(), Self::Error>;

    /// Retire one actor placement: release everything its runtime resource scope and
    /// lexical scope solely owned. Idempotent on an already-retired
    /// placement, mirroring `close_realm`/`retire_scope`'s own all-zero
    /// no-op receipts.
    fn retire_placement(
        &mut self,
        resource_scope: RealmId,
        lexical_scope: ScopeId,
    ) -> PlacementRetirement;
}

impl<H, O> ActorRunTarget for ResidentSession<H, O>
where
    H: DispatchEffect<O> + Send,
    O: OutputSink + Sync,
{
    type Error = ResidentError;
    type Hole = String;

    fn install_actor_execution(
        &mut self,
        context: SessionRunContext,
        effect_policy: EffectRunPolicy,
        live_payload: LivePayloadPolicy,
    ) -> Result<(), Self::Error> {
        self.set_actor_execution(context, effect_policy, live_payload)
    }

    fn retire_placement(
        &mut self,
        resource_scope: RealmId,
        lexical_scope: ScopeId,
    ) -> PlacementRetirement {
        let (frames, handles) = self.close_realm(resource_scope);
        let scope = self.retire_scope(lexical_scope);
        PlacementRetirement {
            frames,
            handles,
            leases: 0,
            scope_roots: scope.roots_released,
        }
    }
}

#[cfg(test)]
mod source_authority_tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn released_certified_facade_capture_refuses_all_retained_observations() {
        use tidepool_runtime::session::{ResidentSession, SessionLib, SessionRunContext};

        let root = tempfile::tempdir().unwrap();
        let effects = tidepool_testing::effect_surface::TestEffectSurface::minimal(&[]).unwrap();
        let mut lib = SessionLib::open(SessionId(9921), root.path())
            .unwrap()
            .with_validation_include(effects.include_paths().to_vec());
        let recovery = crate::recovery::recovery_test_fixture::RecoveryFixture::create(root.path());
        tidepool_testing::with_settlement(|settlement| recovery.attach_root(&mut lib, settlement));
        let mut session = ResidentSession::unbootstrapped(
            frunk::HNil,
            tidepool_mcp::CapturedOutput::new(),
            tidepool_runtime::DEFAULT_NURSERY_SIZE,
            Some(lib),
        );
        let source = session.mint_notebook_scope_with_lease(None).unwrap();
        let scope = source.scope();
        session
            .set_run_context(SessionRunContext {
                lexical_scope: scope,
                ..SessionRunContext::ROOT
            })
            .unwrap();
        crate::start::tests::publish_declaration(
            &mut session,
            &source,
            &effects,
            "data Selected = Selected Int",
        );
        let surface = session.exact_exports_in(scope, &["Selected"]).unwrap();
        let view = session.compile_view_in(scope).unwrap();
        let settled = session
            .with_source_compiler_transaction(
                source.original_source().clone(),
                tidepool_toolchain::artifacts::CompileWorkload::Foreground,
                tidepool_runtime::CompilerTransactionCancellation::new(),
                None,
                |_| {},
                |session, settlement| session.materialize_facade(&surface, &view, settlement),
            )
            .unwrap();
        assert!(settled.close().resources_retired());
        let facade = settled.into_outcome().action.unwrap();
        let projection = Arc::downgrade(facade.projection());
        let imports = ActorSourceImports::from_exact_facades([&facade]);
        let retained = imports.clone();
        assert_eq!(imports.declaration_projections().unwrap().len(), 1);
        let acquired = imports.exact_facades().unwrap();
        let child = ActorSourceImports::from_exact_facades(&acquired);
        drop(acquired);
        drop(facade);
        assert!(projection.upgrade().is_some());
        imports.release_capture();
        assert!(projection.upgrade().is_some());
        assert_eq!(child.declaration_projections().unwrap().len(), 1);
        child.release_capture();
        assert!(projection.upgrade().is_none());
        for observation in [&imports, &retained] {
            assert!(matches!(
                observation.exact_facades(),
                Err(ActorCompileViewError::ReleasedDeclarationCapture)
            ));
            assert!(matches!(
                observation.declaration_projections(),
                Err(ActorCompileViewError::ReleasedDeclarationCapture)
            ));
        }
    }

    struct RetainedTree {
        _tree: Arc<tempfile::TempDir>,
        identities: Vec<String>,
        paths: Vec<PathBuf>,
        evidence: Option<SourceGenerationEvidence>,
    }

    impl RetainedSourceLayer for RetainedTree {
        fn generation_evidence(&self) -> Option<&SourceGenerationEvidence> {
            self.evidence.as_ref()
        }
        fn identities(&self) -> &[String] {
            &self.identities
        }
        fn include_paths(&self) -> &[PathBuf] {
            &self.paths
        }
    }

    fn context(paths: Vec<PathBuf>) -> ActorSessionContext {
        {
            let context_actor = crate::ActorRef::first(crate::ActorId(1));
            let context_placement = ActorPlacement {
                session: SessionId(1),
                resource_scope: RealmId::ROOT,
                lexical_scope: ScopeId::ROOT,
            };
            ActorSessionContext {
                actor: context_actor,
                placement: context_placement,
                effect_policy: EffectRunPolicy::HandleOrSuspend,
                live_payload: LivePayloadPolicy::HASKELL_EFFECT_VALUE,
                source_imports: ActorSourceImports::default(),
                haskell_effects_alias: "[]".into(),
                current_model: None,
                source_layer: paths.into(),
                ..crate::ActorDescriptor::new("fixture", context_placement)
                    .admit_independent_world()
                    .session_context(context_actor)
            }
        }
    }

    #[test]
    fn unowned_default_cannot_select_nonempty_source() {
        let source = CheckpointSourceLayer::default();
        let result = context(vec![PathBuf::from("ambient")]).with_issued_source(&source);
        assert!(matches!(
            result,
            Err(ActorCompileViewError::UnownedSourceLayer)
        ));
        assert!(context(vec![]).with_issued_source(&source).is_ok());
    }

    #[test]
    fn issued_source_preserves_actual_capture_and_immutable_observations() {
        let tree = Arc::new(tempfile::tempdir().unwrap());
        let path = tree.path().to_path_buf();
        let owner: Arc<dyn RetainedSourceLayer> = Arc::new(RetainedTree {
            evidence: None,
            _tree: Arc::clone(&tree),
            identities: vec!["revision:1".into()],
            paths: vec![path.clone()],
        });
        let issuer = SourceLayerIssuer::default();
        let source = issuer.issue(Arc::clone(&owner));
        let retained = source.clone();
        let mut observation = source.include_paths().to_vec();
        observation.clear();
        let selected = context(vec![PathBuf::from("ambient")])
            .with_issued_source(&source)
            .unwrap();
        assert_eq!(selected.source_layer.as_ref(), &[path.clone()]);
        assert_eq!(source.include_paths(), &[path.clone()]);
        drop(selected);
        drop(source);
        drop(owner);
        drop(tree);
        assert!(path.exists());
        drop(retained);
        assert!(!path.exists());
    }

    #[test]
    fn complete_source_graph_excludes_deployment_fallback_and_keeps_exact_capsule() {
        let tree = Arc::new(tempfile::tempdir().unwrap());
        let path = tree.path().to_path_buf();
        let reference = tidepool_runtime::session::GenerationArtifactReference::capture(
            b"immutable graph".to_vec(),
        );
        let owner: Arc<dyn RetainedSourceLayer> = Arc::new(RetainedTree {
            _tree: tree,
            paths: vec![path.clone()],
            identities: vec!["complete:A".into()],
            evidence: Some(SourceGenerationEvidence {
                reference,
                configuration_digest: [7; 32],
            }),
        });
        let source = SourceLayerIssuer::default().issue(owner);
        let selected = context(vec![PathBuf::from("ambient")])
            .with_issued_source(&source)
            .unwrap();
        let ActorSourceRoots::Complete(retained) = &selected.source_layer else {
            panic!("complete authority was erased")
        };
        assert!(retained.same_revision(&source));
        assert_eq!(
            selected
                .source_layer
                .include_paths(&[PathBuf::from("mutable-deployment")]),
            vec![path]
        );
        let ordinary = context(vec![PathBuf::from("helper")]);
        assert_eq!(
            ordinary
                .source_layer
                .include_paths(&[PathBuf::from("deployment")]),
            vec![PathBuf::from("helper"), PathBuf::from("deployment")]
        );
    }

    #[test]
    fn matching_descriptor_does_not_authorize_foreign_source_issuer() {
        let tree = Arc::new(tempfile::tempdir().unwrap());
        let owner: Arc<dyn RetainedSourceLayer> = Arc::new(RetainedTree {
            evidence: None,
            paths: vec![tree.path().to_path_buf()],
            _tree: tree,
            identities: vec!["revision:1".into()],
        });
        let issuer = SourceLayerIssuer::default();
        let foreign = SourceLayerIssuer::default();
        let source = issuer.issue(Arc::clone(&owner));
        let clone = source.clone();
        let other = foreign.issue(owner);
        assert!(issuer.owns(&clone));
        assert_eq!(source.semantic_digest(), clone.semantic_digest());
        assert!(!issuer.owns(&other));
        assert!(!source.same_revision(&other));
        assert_eq!(source.identities(), other.identities());
        assert_eq!(source.include_paths(), other.include_paths());
        assert_ne!(source.semantic_digest(), other.semantic_digest());
    }
}
