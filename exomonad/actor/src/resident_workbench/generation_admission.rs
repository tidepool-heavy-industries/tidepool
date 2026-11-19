//! Admission belongs to the generation issuer, independently of retained code.

use std::sync::Arc;

use tidepool_runtime::session::NotebookGenerationId;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum SourceDependency {
    World(BootstrapWorld),
    Generation(GenerationDependency),
    Unqualified,
}

#[derive(Clone, Debug)]
pub(crate) struct BootstrapWorld(Arc<BootstrapWorldOwner>);

#[derive(Debug)]
struct BootstrapWorldOwner {
    prerequisite: Option<SourcePrerequisite>,
    scope: std::sync::OnceLock<Arc<tidepool_runtime::session::RuntimeLexicalScopeLease>>,
    state: parking_lot::Mutex<WorldState>,
}

struct WorldState {
    phase: WorldPhase,
    claims: usize,
    unconfirmed: usize,
    uncertainty_fence: Option<tidepool_runtime::session::RuntimeSourceFence>,
    publication: Option<Arc<()>>,
}
impl std::fmt::Debug for WorldState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WorldState")
            .field("phase", &self.phase)
            .field("claims", &self.claims)
            .field("unconfirmed", &self.unconfirmed)
            .finish_non_exhaustive()
    }
}
#[derive(Debug)]
enum WorldPhase {
    Bootstrap,
    Publishing(GenerationDependency),
    Bound(GenerationDependency),
    Unavailable(GenerationDependency),
}

impl BootstrapWorld {
    /// Issued once by the actual actor capture owner, before publication.
    pub(crate) fn new(prerequisite: Option<SourcePrerequisite>) -> Self {
        Self(Arc::new(BootstrapWorldOwner {
            prerequisite,
            scope: std::sync::OnceLock::new(),
            state: parking_lot::Mutex::new(WorldState {
                phase: WorldPhase::Bootstrap,
                claims: 0,
                unconfirmed: 0,
                uncertainty_fence: None,
                publication: None,
            }),
        }))
    }
    pub(super) fn prerequisite(&self) -> &Option<SourcePrerequisite> {
        &self.0.prerequisite
    }

    fn open_scope<'a>(
        &'a self,
        state: &'a WorldState,
    ) -> Result<
        Option<&'a Arc<tidepool_runtime::session::RuntimeLexicalScopeLease>>,
        GenerationAdmissionError,
    > {
        match &state.phase {
            WorldPhase::Bootstrap if state.unconfirmed == 0 => {
                Ok(self.0.scope.get().or_else(|| {
                    self.prerequisite()
                        .as_ref()
                        .map(SourcePrerequisite::runtime_lease)
                }))
            }
            WorldPhase::Bound(generation) => Ok(Some(generation.runtime_lease())),
            _ => Err(GenerationAdmissionError::BootstrapUnavailable),
        }
    }

    fn with_open_admission<T>(
        &self,
        admit: impl FnOnce() -> T,
    ) -> Result<T, GenerationAdmissionError> {
        let state = self.0.state.lock();
        let Some(scope) = self.open_scope(&state)?.cloned() else {
            return Ok(admit());
        };
        drop(state);
        #[cfg(test)]
        if let Some(observe) = tests::BOOTSTRAP_SCOPE_SELECTED.take() {
            observe();
        }
        // Publication owns the runtime gate before comparing the World. Use
        // that same order for reservation and recheck scope adoption under it.
        scope.with_open_source_admission(|| {
            let state = self.0.state.lock();
            if !self
                .open_scope(&state)?
                .is_some_and(|current| Arc::ptr_eq(current, &scope))
            {
                return Err(GenerationAdmissionError::StaleSourceLease);
            }
            if matches!(state.phase, WorldPhase::Bound(_)) {
                drop(state);
            }
            Ok(admit())
        })?
    }

    pub(crate) fn adopt_scope(
        &self,
        scope: Arc<tidepool_runtime::session::RuntimeLexicalScopeLease>,
    ) -> Result<(), GenerationAdmissionError> {
        scope.validate_lexical_issuer()?;
        // Scope adoption participates in claim's optimistic world comparison.
        let _state = self.0.state.lock();
        if let Some(existing) = self.0.scope.get() {
            if !Arc::ptr_eq(existing, &scope) {
                return Err(GenerationAdmissionError::StaleSourceLease);
            }
            return Ok(());
        }
        self.0
            .scope
            .set(scope)
            .map_err(|_| GenerationAdmissionError::StaleSourceLease)
    }

    fn claim(&self) -> Result<SourceClaim, GenerationAdmissionError> {
        let scope = {
            let state = self.0.state.lock();
            match &state.phase {
                WorldPhase::Bootstrap if state.unconfirmed == 0 => {
                    self.0.scope.get().cloned().or_else(|| {
                        self.0
                            .prerequisite
                            .as_ref()
                            .map(|parent| parent.runtime_lease().clone())
                    })
                }
                WorldPhase::Bound(dependency) => {
                    let scope = dependency.runtime_lease().clone();
                    drop(state);
                    return Ok(SourceClaim::Runtime(scope.admit_source()?));
                }
                WorldPhase::Bootstrap => {
                    return Err(GenerationAdmissionError::BootstrapBusy {
                        claims: state.claims,
                        unconfirmed: state.unconfirmed,
                    })
                }
                WorldPhase::Publishing(_) | WorldPhase::Unavailable(_) => {
                    return Err(GenerationAdmissionError::BootstrapUnavailable)
                }
            }
        };
        // Source admission precedes the world compare. A competing publication
        // may win, but cannot make this stale bootstrap observation current.
        let prerequisite = scope
            .as_ref()
            .map(|lease| lease.admit_source())
            .transpose()?;
        let mut state = self.0.state.lock();
        if !matches!(state.phase, WorldPhase::Bootstrap) {
            return Err(GenerationAdmissionError::BootstrapUnavailable);
        }
        if state.unconfirmed != 0 {
            return Err(GenerationAdmissionError::BootstrapBusy {
                claims: state.claims,
                unconfirmed: state.unconfirmed,
            });
        }
        let current_scope = self.0.scope.get().cloned().or_else(|| {
            self.0
                .prerequisite
                .as_ref()
                .map(|parent| parent.runtime_lease().clone())
        });
        if !match (&scope, &current_scope) {
            (None, None) => true,
            (Some(before), Some(current)) => Arc::ptr_eq(before, current),
            _ => false,
        } {
            return Err(GenerationAdmissionError::StaleSourceLease);
        }
        state.claims += 1;
        drop(state);
        Ok(SourceClaim::Bootstrap(BootstrapClaim {
            world: self.clone(),
            settled: false,
            prerequisite,
        }))
    }

    pub(super) fn begin_publication(
        &self,
        target: &GenerationDependency,
    ) -> Result<WorldPublication, GenerationAdmissionError> {
        let prerequisite = self
            .0
            .prerequisite
            .as_ref()
            .map(|parent| {
                parent
                    .runtime_lease()
                    .admit_source()
                    .map(|claim| claim.for_publication())
            })
            .transpose()?;
        let scope = self
            .0
            .scope
            .get()
            .ok_or(GenerationAdmissionError::Unqualified)?;
        scope.validate_lexical_issuer()?;
        if !Arc::ptr_eq(scope, target.runtime_lease()) {
            return Err(GenerationAdmissionError::StaleSourceLease);
        }
        let attempt = Arc::new(());
        let fence =
            scope
                .source_admission()
                .fence_if_idle_with(scope.original_source(), |transition| {
                    let mut state = self.0.state.lock();
                    if !matches!(state.phase, WorldPhase::Bootstrap) {
                        return Err(GenerationAdmissionError::BootstrapUnavailable);
                    }
                    if state.claims != 0 || state.unconfirmed != 0 {
                        return Err(GenerationAdmissionError::BootstrapBusy {
                            claims: state.claims,
                            unconfirmed: state.unconfirmed,
                        });
                    }
                    state.phase = WorldPhase::Publishing(target.clone());
                    state.publication = Some(attempt.clone());
                    transition.commit();
                    Ok(())
                })?;
        let fence = match fence {
            Ok(fence) => fence,
            Err(tidepool_runtime::session::SourceFenceTransitionFailure::Refused(error)) => {
                return Err(error)
            }
            Err(tidepool_runtime::session::SourceFenceTransitionFailure::Unconfirmed {
                fence,
                error,
            }) => {
                let mut state = self.0.state.lock();
                state.phase = WorldPhase::Unavailable(target.clone());
                state.uncertainty_fence = Some(fence);
                drop(state);
                if let Some(claim) = prerequisite {
                    claim.retain_unconfirmed();
                }
                return Err(error);
            }
        };
        Ok(WorldPublication {
            world: self.clone(),
            settlement: WorldPublicationSettlement::Armed {
                prerequisite,
                fence: super::PublicationFence::Held(fence),
            },
            visibility: WorldPublicationVisibility {
                world: self.clone(),
                target: target.clone(),
                attempt,
            },
        })
    }
}

impl PartialEq for BootstrapWorld {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}
impl Eq for BootstrapWorld {}

pub(crate) enum SourceClaim {
    Runtime(tidepool_runtime::session::RuntimeSourceLeaseClaim),
    Bootstrap(BootstrapClaim),
}
impl SourceClaim {
    pub(crate) fn retain_unconfirmed(self) {
        match self {
            Self::Runtime(claim) => claim.retain_unconfirmed(),
            Self::Bootstrap(mut claim) => {
                if let Some(scope) = claim.world.0.scope.get() {
                    scope.retain_unconfirmed_source_custody();
                } else if let Some(parent) = &claim.world.0.prerequisite {
                    parent.scope.retain_unconfirmed_source_custody();
                }
                let mut state = claim.world.0.state.lock();
                state.claims -= 1;
                state.unconfirmed += 1;
                claim.settled = true;
                drop(state);
                if let Some(prerequisite) = claim.prerequisite.take() {
                    prerequisite.retain_unconfirmed();
                }
            }
        }
    }
}
pub(crate) struct BootstrapClaim {
    world: BootstrapWorld,
    settled: bool,
    prerequisite: Option<tidepool_runtime::session::RuntimeSourceLeaseClaim>,
}
impl Drop for BootstrapClaim {
    fn drop(&mut self) {
        if !self.settled {
            self.world.0.state.lock().claims -= 1;
        }
    }
}

/// The actual publisher owns this cutoff. Dropping it preserves uncertainty.
pub(super) struct WorldPublication {
    world: BootstrapWorld,
    settlement: WorldPublicationSettlement,
    visibility: WorldPublicationVisibility,
}

enum WorldPublicationSettlement {
    Armed {
        prerequisite: Option<tidepool_runtime::session::RuntimeSourcePublicationPrerequisite>,
        fence: super::PublicationFence,
    },
    Settled,
    UnavailableRecorded,
}

/// Visibility of one prepared attempt, without its fence or settlement rights.
#[derive(Clone)]
pub(super) struct WorldPublicationVisibility {
    world: BootstrapWorld,
    target: GenerationDependency,
    attempt: Arc<()>,
}

impl WorldPublicationVisibility {
    pub(super) fn install(
        &self,
        installed: &super::InstalledToolsState,
        attempt: &Arc<super::ActorPublicationAttempt>,
        generation: Arc<super::ActorGeneration>,
    ) -> bool {
        let mut world = self.world.0.state.lock();
        let mut current = installed.0.lock();
        // `InstalledToolsRecord` keeps installation and reply custody together;
        // publication only owns the availability half.
        let current = &mut current.availability;
        let exact = world
            .publication
            .as_ref()
            .is_some_and(|issued| Arc::ptr_eq(issued, &self.attempt))
            && Arc::ptr_eq(&self.target.0, &generation.dependency().0)
            && Arc::ptr_eq(self.target.runtime_lease(), &generation.scope);
        let live = exact
            && matches!(&world.phase, WorldPhase::Publishing(_))
            && matches!(&*current, super::InstalledToolsAvailability::PublicationInProgress(issued) if Arc::ptr_eq(issued, attempt));
        if exact {
            world.phase = if live {
                WorldPhase::Bound(self.target.clone())
            } else {
                WorldPhase::Unavailable(self.target.clone())
            };
        }
        // A late callback records actual visibility, never operational authority.
        if matches!(&*current,
            super::InstalledToolsAvailability::PublicationInProgress(issued)
            | super::InstalledToolsAvailability::PublicationUnavailable(issued)
            if Arc::ptr_eq(issued, attempt))
        {
            *current = if live {
                super::InstalledToolsAvailability::PublicationVisible {
                    attempt: attempt.clone(),
                    generation,
                }
            } else {
                super::InstalledToolsAvailability::GenerationUnavailable(generation)
            };
        }
        live
    }
}

impl WorldPublication {
    pub(super) fn reserve_scope(
        &self,
        scope: tidepool_runtime::session::UnpublishedNotebookScope,
    ) -> Result<
        tidepool_runtime::session::ReservedNotebookScope,
        (
            tidepool_runtime::session::UnpublishedNotebookScope,
            super::PublicationSettlementError,
        ),
    > {
        match &self.settlement {
            WorldPublicationSettlement::Armed { fence, .. } => fence.reserve_scope(scope),
            _ => Err((scope, super::PublicationSettlementError::ReopenAttempted)),
        }
    }

    pub(super) fn source_publication_view(
        &self,
    ) -> Result<
        tidepool_runtime::session::RuntimeSourcePublicationView,
        super::PublicationSettlementError,
    > {
        match &self.settlement {
            WorldPublicationSettlement::Armed {
                fence,
                prerequisite,
            } => fence.publication_view(prerequisite.as_ref()),
            _ => Err(super::PublicationSettlementError::ReopenAttempted),
        }
    }

    pub(super) fn visibility(&self) -> WorldPublicationVisibility {
        self.visibility.clone()
    }

    pub(super) fn unavailable(&mut self, mark_installed: impl FnOnce()) {
        let WorldPublicationSettlement::Armed {
            prerequisite,
            fence,
        } = &mut self.settlement
        else {
            mark_installed();
            return;
        };
        {
            let mut state = self.world.0.state.lock();
            if state
                .publication
                .as_ref()
                .is_some_and(|issued| Arc::ptr_eq(issued, &self.visibility.attempt))
            {
                state.phase = WorldPhase::Unavailable(self.visibility.target.clone());
                if let super::PublicationFence::Held(held) =
                    std::mem::replace(fence, super::PublicationFence::ReopenAttempted)
                {
                    // A repeated fallback cannot erase a fence already retained.
                    state.uncertainty_fence.get_or_insert(held);
                }
            }
            // Installation has its own exact attempt compare, even if this
            // world's selection changed. Keep the world -> installation order.
            mark_installed();
        }
        if let Some(claim) = prerequisite.take() {
            claim.retain_unconfirmed();
        }
        self.settlement = WorldPublicationSettlement::UnavailableRecorded;
    }

    #[cfg(test)]
    pub(super) fn visible(&mut self, target: &GenerationDependency) {
        let mut state = self.world.0.state.lock();
        match &state.phase {
            WorldPhase::Publishing(expected) if Arc::ptr_eq(&expected.0, &target.0) => {}
            _ => panic!("initial world publication lost its exact owner"),
        }
        state.phase = WorldPhase::Bound(target.clone());
    }
    pub(super) fn confirmed_when(
        &mut self,
        current: impl for<'a> FnOnce(
            tidepool_runtime::session::RuntimeSourceReopen<'a>,
        ) -> Result<(), super::PublicationSettlementError>,
    ) -> Result<
        tidepool_runtime::session::ConfirmedSourcePublication,
        super::PublicationSettlementError,
    > {
        let WorldPublicationSettlement::Armed {
            fence,
            prerequisite,
        } = &mut self.settlement
        else {
            return Err(super::PublicationSettlementError::ReopenAttempted);
        };
        let confirmed = fence.confirm(self.visibility.target.runtime_lease(), prerequisite.as_ref(), |reopen| {
            let mut state = self.world.0.state.lock();
            if !state.publication.as_ref().is_some_and(|issued| Arc::ptr_eq(issued, &self.visibility.attempt))
                || !matches!(&state.phase, WorldPhase::Bound(target) if target.same_prepared(&self.visibility.target)) {
                return Err(super::PublicationSettlementError::SelectionChanged);
            }
            current(reopen)?;
            state.publication = None;
            Ok(())
        })?;
        // Last prerequisite custody drops only after gate/world locks release.
        self.settlement = WorldPublicationSettlement::Settled;
        Ok(confirmed)
    }
    #[cfg(test)]
    pub(super) fn confirmed(mut self) {
        self.confirmed_when(|reopen| {
            reopen.commit();
            Ok(())
        })
        .unwrap();
    }
    pub(super) fn refused_when(
        &mut self,
        current: impl for<'a> FnOnce(
            tidepool_runtime::session::RuntimeSourceReopen<'a>,
        ) -> Result<(), super::PublicationSettlementError>,
    ) -> Result<tidepool_runtime::session::OwnSourceFenceReopened, super::PublicationSettlementError>
    {
        let WorldPublicationSettlement::Armed { fence, .. } = &mut self.settlement else {
            return Err(super::PublicationSettlementError::ReopenAttempted);
        };
        let reopened = fence.reopen(self.visibility.target.runtime_lease(), |reopen| {
            let mut state = self.world.0.state.lock();
            if !state
                .publication
                .as_ref()
                .is_some_and(|issued| Arc::ptr_eq(issued, &self.visibility.attempt))
                || !matches!(state.phase, WorldPhase::Publishing(_))
            {
                return Err(super::PublicationSettlementError::SelectionChanged);
            }
            current(reopen)?;
            state.phase = WorldPhase::Bootstrap;
            state.publication = None;
            Ok(())
        })?;
        self.settlement = WorldPublicationSettlement::Settled;
        Ok(reopened)
    }
    #[cfg(test)]
    pub(super) fn refused(mut self) {
        self.refused_when(|reopen| {
            reopen.commit();
            Ok(())
        })
        .unwrap();
    }
}
impl Drop for WorldPublication {
    fn drop(&mut self) {
        self.unavailable(|| {});
    }
}

impl SourceDependency {
    pub(crate) fn source_lease(
        &self,
    ) -> Result<Arc<tidepool_runtime::session::RuntimeLexicalScopeLease>, GenerationAdmissionError>
    {
        match self {
            Self::Generation(dependency) => Ok(dependency.0.scope.clone()),
            Self::World(world) => match &world.0.state.lock().phase {
                WorldPhase::Bootstrap => world
                    .0
                    .scope
                    .get()
                    .cloned()
                    .ok_or(GenerationAdmissionError::Unqualified),
                WorldPhase::Bound(dependency) => Ok(dependency.0.scope.clone()),
                _ => Err(GenerationAdmissionError::BootstrapUnavailable),
            },
            Self::Unqualified => Err(GenerationAdmissionError::Unqualified),
        }
    }

    pub(crate) fn adopt_final_scope<H, O>(
        &self,
        session: &mut tidepool_runtime::session::ResidentSession<H, O>,
        scope: tidepool_codegen::scope::ScopeId,
    ) -> Result<(), crate::ResidentActorWorkbenchError>
    where
        H: tidepool_effect::dispatch::DispatchEffect<O> + Send,
        O: tidepool_runtime::session::OutputSink + Sync,
    {
        if let Self::World(world) = self {
            if world.0.scope.get().is_none() {
                let lease = session
                    .adopt_initial_notebook_scope_with_source(
                        scope,
                        world
                            .prerequisite()
                            .as_ref()
                            .map(|p| p.runtime_lease().clone()),
                    )
                    .map_err(tidepool_runtime::session::ResidentError::Session)?;
                world.adopt_scope(lease)?;
            }
        }
        Ok(())
    }

    /// Actor bootstrap accounting supplements, but never replaces, the lower lease.
    pub(crate) fn claim_actor_world(
        &self,
    ) -> Result<Option<SourceClaim>, GenerationAdmissionError> {
        let Self::World(world) = self else {
            return Ok(None);
        };
        let mut state = world.0.state.lock();
        match state.phase {
            WorldPhase::Bootstrap if state.unconfirmed == 0 => {
                state.claims += 1;
                Ok(Some(SourceClaim::Bootstrap(BootstrapClaim {
                    world: world.clone(),
                    settled: false,
                    prerequisite: None,
                })))
            }
            WorldPhase::Bound(_) => Ok(None),
            _ => Err(GenerationAdmissionError::BootstrapUnavailable),
        }
    }

    pub(crate) fn claim(&self) -> Result<SourceClaim, GenerationAdmissionError> {
        let lease = match self {
            Self::World(world) => world.0.scope.get().cloned(),
            Self::Generation(generation) => Some(generation.0.scope.clone()),
            Self::Unqualified => None,
        };
        if let Some(lease) = &lease {
            lease.validate_lexical_issuer()?;
        }
        let claim = match self {
            Self::World(world) => world.claim(),
            Self::Generation(dependency) => Ok(SourceClaim::Runtime(
                dependency.runtime_lease().admit_source()?,
            )),
            Self::Unqualified => Err(GenerationAdmissionError::Unqualified),
        }?;
        if let Some(lease) = &lease {
            lease.validate_lexical_issuer()?;
        }
        Ok(claim)
    }

    /// Claim the capturing actor's source for startup and retain its gate for
    /// the child. A record actor can have a live scope before it has ever
    /// published a notebook generation of its own.
    pub(crate) fn claim_child_prerequisite(
        &self,
        installation: Option<&BootstrapSourceSelection>,
    ) -> Result<(SourceClaim, SourcePrerequisite), GenerationAdmissionError> {
        match self {
            Self::Generation(generation) => Ok((self.claim()?, generation.clone().into())),
            Self::World(world) => {
                // Scope adoption is one-way. Require the actor's own scope before
                // claiming so an ancestor-only bootstrap claim cannot authorize it.
                let scope = world.0.scope.get();
                let claim = self.claim()?;
                let scope = scope.ok_or(GenerationAdmissionError::BootstrapUnavailable)?;
                let prerequisite = match &world.0.state.lock().phase {
                    WorldPhase::Bound(generation) => generation.clone().into(),
                    WorldPhase::Bootstrap => {
                        let origin = match world.prerequisite() {
                            Some(parent) => parent.origin.clone(),
                            None => SourceOrigin::Bootstrap {
                                _source: installation
                                    .filter(|selected| &selected.world == world)
                                    .ok_or(GenerationAdmissionError::BootstrapUnavailable)?
                                    .source
                                    .clone(),
                            },
                        };
                        SourcePrerequisite {
                            origin,
                            scope: scope.clone(),
                        }
                    }
                    _ => return Err(GenerationAdmissionError::BootstrapUnavailable),
                };
                Ok((claim, prerequisite))
            }
            Self::Unqualified => Err(GenerationAdmissionError::Unqualified),
        }
    }

    /// Directory membership follows the issued source alias and exact lower
    /// ancestry, including bootstrap reservations recorded before publication.
    pub(crate) fn depends_on(&self, generation: &GenerationDependency) -> bool {
        match self {
            Self::Generation(dependency) => dependency.depends_on(generation),
            Self::World(world) => world.0.scope.get().map_or_else(
                || {
                    world.0.prerequisite.as_ref().is_some_and(|parent| {
                        parent
                            .scope
                            .source_admission()
                            .depends_on(generation.runtime_admission())
                    })
                },
                |scope| {
                    scope
                        .source_admission()
                        .depends_on(generation.runtime_admission())
                },
            ),
            Self::Unqualified => false,
        }
    }

    pub(crate) fn generation(&self) -> Option<&GenerationDependency> {
        match self {
            Self::Generation(dependency) => Some(dependency),
            Self::World(_) | Self::Unqualified => None,
        }
    }

    pub(crate) fn with_open_admission<T>(
        &self,
        admit: impl FnOnce() -> T,
    ) -> Result<T, GenerationAdmissionError> {
        match self {
            Self::World(world) => world.with_open_admission(admit),
            Self::Generation(dependency) => dependency.with_open_admission(admit),
            Self::Unqualified => Err(GenerationAdmissionError::Unqualified),
        }
    }
}

#[derive(Clone)]
pub(crate) struct GenerationDependency(Arc<GenerationAdmissionOwner>);

/// Frozen workbench source paired with the bootstrap World that installed it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct BootstrapSourceSelection {
    world: BootstrapWorld,
    source: crate::CheckpointSourceLayer,
}

impl BootstrapSourceSelection {
    pub(crate) fn from_snapshot(snapshot: &super::ActorRequestSnapshot) -> Option<Self> {
        let super::ActorRequestSnapshot::Bootstrap(installation) = snapshot else {
            return None;
        };
        match installation.source_dependency() {
            SourceDependency::World(world)
                if world.prerequisite().is_none() && installation.source().is_owned() =>
            {
                Some(Self {
                    world: world.clone(),
                    source: installation.source().clone(),
                })
            }
            _ => None,
        }
    }
}

/// Source custody for an authored child. The runtime scope includes each
/// enclosing actor's gate. The origin retains the issuing installation's layer.
#[derive(Clone, Debug)]
pub(crate) struct SourcePrerequisite {
    origin: SourceOrigin,
    scope: Arc<tidepool_runtime::session::RuntimeLexicalScopeLease>,
}

#[derive(Debug, Clone)]
enum SourceOrigin {
    Published {
        _generation: GenerationDependency,
    },
    Bootstrap {
        _source: crate::CheckpointSourceLayer,
    },
}

impl From<GenerationDependency> for SourcePrerequisite {
    fn from(generation: GenerationDependency) -> Self {
        Self {
            scope: generation.runtime_lease().clone(),
            origin: SourceOrigin::Published {
                _generation: generation,
            },
        }
    }
}

impl SourcePrerequisite {
    #[cfg(test)]
    fn published_generation(&self) -> &GenerationDependency {
        match &self.origin {
            SourceOrigin::Published { _generation } => _generation,
            SourceOrigin::Bootstrap { .. } => panic!("expected published generation"),
        }
    }

    pub(crate) fn runtime_lease(
        &self,
    ) -> &Arc<tidepool_runtime::session::RuntimeLexicalScopeLease> {
        &self.scope
    }
}

struct GenerationAdmissionOwner {
    actor: crate::ActorRef,
    generation: NotebookGenerationId,
    _source: crate::CheckpointSourceLayer,
    admission: tidepool_runtime::session::RuntimeSourceAdmission,
    scope: Arc<tidepool_runtime::session::RuntimeLexicalScopeLease>,
    prerequisite: Option<SourcePrerequisite>,
}

pub use tidepool_runtime::session::SourceAdmissionError as GenerationAdmissionError;

impl std::fmt::Debug for GenerationDependency {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GenerationDependency")
            .field("actor", &self.actor())
            .field("generation", &self.generation())
            .finish_non_exhaustive()
    }
}
impl PartialEq for GenerationDependency {
    fn eq(&self, other: &Self) -> bool {
        self.same_owner(other)
    }
}
impl Eq for GenerationDependency {}

impl GenerationDependency {
    pub(super) fn new(
        actor: crate::ActorRef,
        generation: NotebookGenerationId,
        source: crate::CheckpointSourceLayer,
        scope: &Arc<tidepool_runtime::session::RuntimeLexicalScopeLease>,
        prerequisite: Option<SourcePrerequisite>,
    ) -> Self {
        Self(Arc::new(GenerationAdmissionOwner {
            actor,
            generation,
            _source: source,
            admission: scope.source_admission().clone(),
            scope: scope.clone(),
            prerequisite,
        }))
    }
    pub(crate) fn actor(&self) -> crate::ActorRef {
        self.0.actor
    }
    pub(crate) fn generation(&self) -> NotebookGenerationId {
        self.0.generation
    }
    pub(crate) fn same_owner(&self, other: &Self) -> bool {
        self.0.admission.same_owner(&other.0.admission)
    }
    pub(super) fn same_prepared(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0) && Arc::ptr_eq(self.runtime_lease(), other.runtime_lease())
    }
    pub(crate) fn depends_on(&self, other: &Self) -> bool {
        self.0.admission.depends_on(&other.0.admission)
    }
    pub(crate) fn prerequisite(&self) -> &Option<SourcePrerequisite> {
        &self.0.prerequisite
    }
    pub(crate) fn runtime_admission(&self) -> &tidepool_runtime::session::RuntimeSourceAdmission {
        &self.0.admission
    }
    pub(crate) fn runtime_lease(
        &self,
    ) -> &Arc<tidepool_runtime::session::RuntimeLexicalScopeLease> {
        &self.0.scope
    }
    pub(crate) fn with_open_admission<T>(
        &self,
        admit: impl FnOnce() -> T,
    ) -> Result<T, GenerationAdmissionError> {
        self.0.scope.with_open_source_admission(admit)
    }
    pub(crate) fn fence(&self) -> Result<GenerationFence, GenerationAdmissionError> {
        Ok(GenerationFence {
            dependency: self.clone(),
            fence: self.0.admission.fence()?,
        })
    }

    pub(super) fn fence_selected_with(
        &self,
        compare: impl for<'a> FnOnce(
            tidepool_runtime::session::RuntimeSourceFenceTransition<'a>,
        ) -> Result<(), super::PublicationSettlementError>,
    ) -> super::ActorGenerationRetirementCutoff {
        let retain = |fence| {
            GenerationRetirementFence::new(GenerationFence {
                dependency: self.clone(),
                fence,
            })
        };
        match self
            .runtime_admission()
            .fence_with(self.runtime_lease().original_source(), compare)
        {
            Ok(Ok(fence)) => super::ActorGenerationRetirementCutoff::Fenced(retain(fence)),
            Ok(Err(tidepool_runtime::session::SourceFenceTransitionFailure::Refused(error))) => {
                super::ActorGenerationRetirementCutoff::Refused(
                    super::ActorPublicationGuard::cutoff_error(error),
                )
            }
            Ok(Err(tidepool_runtime::session::SourceFenceTransitionFailure::Unconfirmed {
                fence,
                error,
            })) => super::ActorGenerationRetirementCutoff::Unconfirmed {
                fence: retain(fence),
                error: super::ActorPublicationGuard::cutoff_error(error),
            },
            Err(error) => super::ActorGenerationRetirementCutoff::Refused(
                super::ActorPublicationGuard::cutoff_error(error.into()),
            ),
        }
    }
}

#[must_use]
pub(crate) struct GenerationFence {
    dependency: GenerationDependency,
    fence: tidepool_runtime::session::RuntimeSourceFence,
}

/// The retirement attempt retains the exact original even after reopening has
/// consumed its lower fence. A failed attempt cannot manufacture a fresh fence.
pub(crate) struct GenerationRetirementFence {
    state: GenerationRetirementFenceState,
}

enum GenerationRetirementFenceState {
    Held(GenerationFence),
    ReopenAttempted(GenerationDependency),
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum GenerationRetirementFenceError {
    #[error("the original retirement fence was consumed by a reopen attempt")]
    ReopenAttempted,
    #[error(transparent)]
    Admission(#[from] GenerationAdmissionError),
}

impl GenerationRetirementFence {
    pub(crate) fn new(fence: GenerationFence) -> Self {
        Self {
            state: GenerationRetirementFenceState::Held(fence),
        }
    }

    pub(crate) fn dependency(&self) -> &GenerationDependency {
        match &self.state {
            GenerationRetirementFenceState::Held(fence) => fence.dependency(),
            GenerationRetirementFenceState::ReopenAttempted(dependency) => dependency,
        }
    }

    fn held(&self) -> Result<&GenerationFence, GenerationRetirementFenceError> {
        match &self.state {
            GenerationRetirementFenceState::Held(fence) => Ok(fence),
            GenerationRetirementFenceState::ReopenAttempted(_) => {
                Err(GenerationRetirementFenceError::ReopenAttempted)
            }
        }
    }

    pub(crate) fn pending_claims(&self) -> Result<usize, GenerationRetirementFenceError> {
        Ok(self.held()?.pending_claims())
    }

    pub(crate) async fn wait_for_claims(&self) -> Result<(), GenerationRetirementFenceError> {
        Ok(self.held()?.wait_for_claims().await?)
    }

    pub(crate) fn retire(
        self,
        successor: NotebookGenerationId,
    ) -> Result<
        tidepool_runtime::session::RuntimeSourceRetirementProof,
        (Self, GenerationRetirementFenceError),
    > {
        self.retire_with_checked_return(successor, None)
    }

    pub(crate) fn retire_with_checked_return(
        self,
        successor: NotebookGenerationId,
        checked_return: Option<tidepool_runtime::session::RuntimeCheckedReturnOwner>,
    ) -> Result<
        tidepool_runtime::session::RuntimeSourceRetirementProof,
        (Self, GenerationRetirementFenceError),
    > {
        match self.state {
            GenerationRetirementFenceState::Held(fence) => fence
                .retire_with_checked_return(successor, checked_return)
                .map_err(|(fence, error)| (Self::new(fence), error.into())),
            state @ GenerationRetirementFenceState::ReopenAttempted(_) => Err((
                Self { state },
                GenerationRetirementFenceError::ReopenAttempted,
            )),
        }
    }

    pub(super) fn validate_held(&self) -> Result<(), super::PublicationSettlementError> {
        match self.state {
            GenerationRetirementFenceState::Held(_) => Ok(()),
            GenerationRetirementFenceState::ReopenAttempted(_) => {
                Err(super::PublicationSettlementError::ReopenAttempted)
            }
        }
    }

    pub(super) fn reopen_with(
        &mut self,
        settle: impl for<'a> FnOnce(
            tidepool_runtime::session::RuntimeSourceReopen<'a>,
        ) -> Result<(), super::PublicationSettlementError>,
    ) -> Result<(), super::PublicationSettlementError> {
        let replacement =
            GenerationRetirementFenceState::ReopenAttempted(self.dependency().clone());
        let GenerationRetirementFenceState::Held(fence) =
            std::mem::replace(&mut self.state, replacement)
        else {
            return Err(super::PublicationSettlementError::ReopenAttempted);
        };
        fence
            .fence
            .reopen_with(fence.dependency.runtime_lease().original_source(), settle)?
            .map(|_reopened| ())
    }
}

impl GenerationFence {
    pub(crate) fn dependency(&self) -> &GenerationDependency {
        &self.dependency
    }
    pub(crate) fn pending_claims(&self) -> usize {
        self.fence.pending_claims()
    }
    pub(crate) async fn wait_for_claims(&self) -> Result<(), GenerationAdmissionError> {
        self.fence.wait_for_claims().await
    }
    #[cfg(test)]
    pub(crate) fn reopen(self) -> Result<(), GenerationAdmissionError> {
        let lease = self.dependency.runtime_lease();
        self.fence
            .reopen_with(lease.original_source(), |reopen| {
                reopen.commit();
                Ok::<_, ()>(())
            })
            .map(|settled| {
                settled.expect("an unconditional commit settles the fence");
            })
    }
    pub(crate) fn retire(
        self,
        successor: NotebookGenerationId,
    ) -> Result<
        tidepool_runtime::session::RuntimeSourceRetirementProof,
        (Self, GenerationAdmissionError),
    > {
        self.retire_with_checked_return(successor, None)
    }

    pub(crate) fn retire_with_checked_return(
        self,
        successor: NotebookGenerationId,
        checked_return: Option<tidepool_runtime::session::RuntimeCheckedReturnOwner>,
    ) -> Result<
        tidepool_runtime::session::RuntimeSourceRetirementProof,
        (Self, GenerationAdmissionError),
    > {
        let Self { dependency, fence } = self;
        fence
            .retire_with_checked_return(successor, checked_return)
            .map_err(|(fence, error)| (Self { dependency, fence }, error))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tidepool_runtime::session::PersistentSession;

    struct History {
        session: PersistentSession,
        scopes: Vec<Arc<tidepool_runtime::session::RuntimeLexicalScopeLease>>,
    }
    impl History {
        fn new() -> Self {
            Self {
                session: PersistentSession::new(None, 1024),
                scopes: Vec::new(),
            }
        }
    }

    fn generation(
        history: &mut History,
        id: NotebookGenerationId,
        prerequisite: Option<SourcePrerequisite>,
    ) -> GenerationDependency {
        let scope = history
            .session
            .mint_notebook_scope_with_lease(
                prerequisite
                    .as_ref()
                    .map(|parent| parent.runtime_lease().clone()),
            )
            .unwrap();
        let dependency = GenerationDependency::new(
            crate::ActorRef::first(crate::ActorId(71)),
            id,
            crate::CheckpointSourceLayer::default(),
            &scope,
            prerequisite,
        );
        history.scopes.push(scope);
        dependency
    }

    #[test]
    fn compiler_panic_preserves_generation_blocker_after_confirmed_physical_close() {
        use crate::termination::{CompilerWorkClose, GenerationCompilerSource};

        for unwind in [false, true] {
            let mut history = History::new();
            let selected = generation(&mut history, NotebookGenerationId::INITIAL, None);
            let unrelated = generation(&mut history, NotebookGenerationId::INITIAL, None);
            let source = SourceDependency::Generation(selected.clone());
            let retained = crate::RetainedActorExit::new();
            let services = crate::capabilities::WorkbenchServices::new();
            let owner = services
                .with_compiler_owner(super::super::CompilerCloseOwner::ActorLifecycle(
                    retained.clone(),
                ))
                .with_source_dependency(&source);
            let ticket = owner.admit_work().unwrap();
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                ticket.run(|_| {
                    if unwind {
                        panic!("generation compiler owner unwind");
                    }
                });
            }));
            assert_eq!(outcome.is_err(), unwind);
            let close =
                CompilerWorkClose::Settled(tidepool_runtime::CompilerTransactionClose::NotStarted);
            assert_eq!(retained.compiler_close_observations(), vec![close.clone()]);
            let blockers = retained.generation_compiler_observations(&selected);
            if unwind {
                assert_eq!(blockers.len(), 1);
                assert_eq!(blockers[0].registration, 0);
                assert_eq!(blockers[0].close, close);
                assert_eq!(blockers[0].source, GenerationCompilerSource::Dependent);
                assert!(source.with_open_admission(|| ()).is_err());
            } else {
                assert!(blockers.is_empty());
                assert!(source.with_open_admission(|| ()).is_ok());
            }
            assert!(retained
                .generation_compiler_observations(&unrelated)
                .is_empty());
        }
    }

    #[tokio::test]
    async fn resident_inventory_preserves_exact_coordinator_compiler_and_sibling_activity() {
        let mut history = History::new();
        let dependency = generation(&mut history, NotebookGenerationId::INITIAL, None);
        crate::resident_actor::assert_owner_observation_contract(dependency).await;
    }

    #[tokio::test]
    async fn generation_population_observes_compilers_before_resident_registration() {
        use crate::local_actor::run_control::GenerationCompilerOwner;
        use crate::termination::GenerationCompilerSource;
        let mut history = History::new();
        let a = generation(&mut history, NotebookGenerationId::INITIAL, None);
        let b = generation(&mut history, NotebookGenerationId::INITIAL, None);
        let source_a = SourceDependency::Generation(a.clone());
        let source_b = SourceDependency::Generation(b.clone());
        let original_a = a.runtime_lease().clone();
        let (directory, owner_task) = crate::LocalActorDirectory::start().await.unwrap();
        let (admitted, admission) = tokio::sync::oneshot::channel();
        let (release, released) = tokio::sync::oneshot::channel();
        let operation: crate::local_actor::run_control::RootOperation = Box::new(move |ticket| {
            Box::pin(async move {
                let scope = crate::capabilities::CompilerOwnerScope::current().unwrap();
                let pending_a = scope
                    .clone()
                    .with_source_dependency(&source_a)
                    .admit_work()
                    .unwrap();
                let pending_original = scope.admit_continuation().unwrap();
                pending_original
                    .bind_original_source(original_a.original_source().clone())
                    .unwrap();
                let pending_b = scope
                    .clone()
                    .with_source_dependency(&source_b)
                    .admit_work()
                    .unwrap();
                let pending_unknown = scope.admit_continuation().unwrap();
                scope
                    .with_source_dependency(&source_a)
                    .admit_work()
                    .unwrap()
                    .run(|_| ());
                admitted.send(ticket.id).unwrap();
                released.await.unwrap();
                for pending in [pending_a, pending_original, pending_b, pending_unknown] {
                    pending.run(|_| ());
                }
                (
                    Err(
                        std::io::Error::other("preparation control allocates no native resource")
                            .into(),
                    ),
                    crate::CleanupComponentOutcome::Confirmed,
                )
            })
        });
        let preparing_directory = directory.clone();
        let preparing =
            tokio::spawn(async move { preparing_directory.prepare_root(operation).await });
        let id = tokio::time::timeout(std::time::Duration::from_secs(10), admission)
            .await
            .unwrap()
            .unwrap();
        let fence = a.fence().unwrap();
        let population = directory.generation_population(&fence).await.unwrap();
        assert!(
            population.resources.is_empty(),
            "the mixed preparation has no container source label"
        );
        assert_eq!(population.compilers.len(), 3);
        for (registration, source) in [
            (0, GenerationCompilerSource::Dependent),
            (1, GenerationCompilerSource::Dependent),
            (3, GenerationCompilerSource::Unclassified),
        ] {
            let observed = population
                .compilers
                .iter()
                .find(|compiler| compiler.compiler.registration == registration)
                .unwrap();
            assert_eq!(observed.owner, GenerationCompilerOwner::Preparation(id));
            assert_eq!(observed.compiler.close, crate::CompilerWorkClose::Pending);
            assert_eq!(observed.compiler.source, source);
        }
        assert!(
            b.runtime_lease().admit_source().is_ok(),
            "independent B remains admitted"
        );
        release.send(()).unwrap();
        assert!(preparing.await.unwrap().unwrap().is_err());
        assert!(
            directory
                .generation_population(&fence)
                .await
                .unwrap()
                .compilers
                .is_empty(),
            "confirmed END receipts are inert even while retained by preparation history"
        );
        fence.reopen().unwrap();
        directory.stop_owner_for_test().await;
        owner_task.await.unwrap();
    }

    /// Owner-cluster controls use real canonical runtime leases and the actual
    /// publication/visibility entry. They allocate no compiler code or durable head.
    struct PublicationFixture {
        _history: History,
        preparation: Option<crate::CompilerPreparationOwner>,
        source: SourceDependency,
        state: Arc<super::super::InstalledToolsState>,
        generation: Arc<super::super::ActorGeneration>,
        expected: super::super::ActorRequestSnapshot,
    }

    impl PublicationFixture {
        fn new() -> Self {
            Self::with_prerequisite(false)
        }

        fn with_prerequisite(external: bool) -> Self {
            let mut history = History::new();
            let prerequisite = external.then(|| {
                let scope = history
                    .session
                    .mint_notebook_scope_with_lease(None)
                    .unwrap();
                let parent = GenerationDependency::new(
                    crate::ActorRef::first(crate::ActorId(99)),
                    NotebookGenerationId::INITIAL,
                    crate::CheckpointSourceLayer::default(),
                    &scope,
                    None,
                );
                history.scopes.push(scope);
                SourcePrerequisite::from(parent)
            });
            let dependency = generation(
                &mut history,
                NotebookGenerationId::INITIAL,
                prerequisite.clone(),
            );
            let world = BootstrapWorld::new(prerequisite);
            world
                .adopt_scope(dependency.runtime_lease().clone())
                .unwrap();
            let source = SourceDependency::World(world);
            let placement = crate::ActorPlacement {
                session: tidepool_repr::SessionId(71),
                resource_scope: tidepool_codegen::suspension::RealmId::ROOT,
                lexical_scope: dependency.runtime_lease().scope(),
            };
            let descriptor = crate::ActorDescriptor::new("publication owner component", placement)
                .with_persistence_policy(crate::ActorPersistencePolicy::Ephemeral)
                .with_source_dependency(SourceDependency::Generation(dependency.clone()));
            let context = descriptor.session_context(dependency.actor());
            let owner = crate::resident_actor::WorkbenchPublicOwner::prepare_generation(
                &context,
                &descriptor,
                dependency.runtime_lease(),
                None,
            )
            .unwrap()
            .bind(None);
            let installation = super::super::InstalledToolLease::new(
                dependency.actor(),
                crate::CheckpointSourceLayer::default(),
                None,
            )
            .with_source_dependency(&source);
            let state = Arc::new(super::super::InstalledToolsState::default());
            state
                .install_bootstrap(
                    super::super::BootstrapExpectation::Empty,
                    installation.clone(),
                )
                .unwrap();
            let expected = super::super::ActorRequestSnapshot::Bootstrap(installation.clone());
            let generation = Arc::new(super::super::ActorGeneration {
                id: dependency.generation(),
                installation: installation
                    .with_source_dependency(&SourceDependency::Generation(dependency.clone())),
                context,
                scope: dependency.runtime_lease().clone(),
                public_owner: owner,
                prompts: tidepool_runtime::session::ComposedPromptSnapshot::capture(String::new()),
                configuration_digest: [0; 32],
                durable: None,
            });
            Self {
                _history: history,
                preparation: Some(crate::CompilerPreparationOwner::new()),
                source,
                state,
                generation,
                expected,
            }
        }

        fn after_confirmed_c() -> Self {
            Self::replacement(false)
        }

        fn replacement(external: bool) -> Self {
            let mut fixture = Self::with_prerequisite(external);
            let mut initial =
                fixture.reserve(tidepool_runtime::session::PublicationDecision::new());
            assert!(initial
                .visibility()
                .unwrap()
                .install(fixture.generation.clone()));
            initial.confirmed().unwrap();
            let predecessor = fixture.generation.clone();
            let dependency = generation(
                &mut fixture._history,
                predecessor.id.next().unwrap(),
                predecessor.dependency().prerequisite().clone(),
            );
            let mut context = predecessor.context.clone();
            context.placement.lexical_scope = dependency.runtime_lease().scope();
            context.source_dependency = SourceDependency::Generation(dependency.clone());
            let descriptor =
                crate::ActorDescriptor::new("replacement publication component", context.placement)
                    .with_persistence_policy(crate::ActorPersistencePolicy::Ephemeral)
                    .with_source_dependency(context.source_dependency().clone());
            let public_owner = crate::resident_actor::WorkbenchPublicOwner::prepare_generation(
                &context,
                &descriptor,
                dependency.runtime_lease(),
                None,
            )
            .unwrap()
            .bind(None);
            fixture.generation = Arc::new(super::super::ActorGeneration {
                id: dependency.generation(),
                installation: predecessor
                    .installation
                    .clone()
                    .with_source_dependency(&SourceDependency::Generation(dependency.clone())),
                context,
                scope: dependency.runtime_lease().clone(),
                public_owner,
                prompts: predecessor.prompts.clone(),
                configuration_digest: [0; 32],
                durable: None,
            });
            fixture.source = SourceDependency::Generation(predecessor.dependency().clone());
            fixture.expected = super::super::ActorRequestSnapshot::Generation(predecessor);
            fixture
        }

        fn assert_candidate_unavailable(&self) {
            match self.generation.installation.source_dependency().claim() {
                Err(GenerationAdmissionError::Closed { scope, .. }) => {
                    assert_eq!(scope, self.generation.scope.scope());
                }
                Err(GenerationAdmissionError::Unconfirmed { scope, count }) => {
                    let parent = self
                        .generation
                        .dependency()
                        .prerequisite()
                        .as_ref()
                        .unwrap();
                    assert_eq!(scope, parent.runtime_lease().scope());
                    assert_eq!(count, 1);
                }
                _ => panic!("candidate or its exact prerequisite must refuse source admission"),
            }
            assert!(self.state.snapshot_for_call().is_err());
            assert!(self.state.current_generation().is_none());
        }

        fn reserve(
            &self,
            decision: Arc<tidepool_runtime::session::PublicationDecision>,
        ) -> super::super::ActorPublicationGuard {
            super::super::ActorPublicationGuard::reserve(
                self.state.clone(),
                self.expected.clone(),
                self.generation.dependency().clone(),
                &self.source,
                decision,
                super::super::ActorPublicationOwner::Preparation(
                    self.preparation.as_ref().unwrap().client(),
                ),
            )
            .unwrap()
            .unwrap()
        }

        fn assert_unavailable(&self) {
            assert!(self.source.claim().is_err());
            assert!(self.state.snapshot_for_call().is_err());
            assert!(matches!(
                self.state.observe(),
                super::super::InstalledToolsObservation::SourceUnavailable(_)
            ));
        }
    }

    fn capture_original(
        owner: &mut super::super::ActorPublicationGuard,
    ) -> GenerationRetirementFence {
        match owner.fence_original() {
            super::super::ActorGenerationRetirementCutoff::Fenced(fence) => fence,
            _ => panic!("the selected publication owner must issue its original cutoff"),
        }
    }

    #[test]
    fn retirement_after_visible_component_publication_keeps_original_on_error() {
        let fixture = PublicationFixture::replacement(false);
        let mut owner = fixture.reserve(tidepool_runtime::session::PublicationDecision::new());
        let expected = fixture.expected.generation().unwrap().clone();
        let claim = expected.scope.admit_source().unwrap();
        let original = capture_original(&mut owner);
        // This exercises the actual component publication owner. It has no
        // compiler body or durable head; those belong to the Rooted control.
        assert!(owner
            .visibility()
            .unwrap()
            .install(fixture.generation.clone()));
        owner.confirmed().unwrap();
        let successor = fixture.generation.id;
        let Err((original, error)) = original.retire(successor) else {
            panic!("the outstanding original action must refuse retirement");
        };
        assert!(matches!(
            error,
            GenerationRetirementFenceError::Admission(GenerationAdmissionError::Closed {
                scope,
                phase: tidepool_runtime::session::SourceAdmissionPhase::Fenced { .. },
            }) if scope == expected.scope.scope()
        ));
        assert!(original.dependency().same_prepared(expected.dependency()));
        assert_eq!(original.pending_claims().unwrap(), 1);
        assert!(expected.scope.admit_source().is_err());
        assert!(Arc::ptr_eq(
            &fixture.state.current_generation().unwrap(),
            &fixture.generation
        ));
        drop(claim);
        assert!(original.retire(successor).is_ok());
        assert!(matches!(
            expected.scope.admit_source(),
            Err(GenerationAdmissionError::Closed {
                phase: tidepool_runtime::session::SourceAdmissionPhase::Retired { successor: actual },
                ..
            }) if actual == successor
        ));
        assert!(fixture.generation.scope.admit_source().is_ok());
    }

    #[test]
    fn retirement_retains_unconfirmed_and_stale_original_with_typed_cause() {
        for stale in [false, true] {
            let mut history = History::new();
            let dependency = generation(&mut history, NotebookGenerationId::INITIAL, None);
            let claim = dependency.runtime_lease().admit_source().unwrap();
            let original = GenerationRetirementFence::new(dependency.fence().unwrap());
            let expected = if stale {
                drop(claim);
                history
                    .session
                    .retire_scope(dependency.runtime_lease().scope());
                GenerationAdmissionError::StaleFence
            } else {
                claim.retain_unconfirmed();
                GenerationAdmissionError::Unconfirmed {
                    scope: dependency.runtime_lease().scope(),
                    count: 1,
                }
            };
            let Err((original, error)) = original.retire(NotebookGenerationId::INITIAL) else {
                panic!("a refused original must remain owned");
            };
            assert!(matches!(
                error,
                GenerationRetirementFenceError::Admission(actual) if actual == expected
            ));
            assert!(original.dependency().same_prepared(&dependency));
            let Err((original, error)) = original.retire(NotebookGenerationId::INITIAL) else {
                panic!("an unchanged refusal must retain the same cause and original");
            };
            assert!(matches!(
                error,
                GenerationRetirementFenceError::Admission(actual) if actual == expected
            ));
            assert!(original.dependency().same_prepared(&dependency));
        }
    }

    #[test]
    fn retirement_reopen_attempt_error_returns_consumed_original_state() {
        let fixture = PublicationFixture::replacement(false);
        let mut owner = fixture.reserve(tidepool_runtime::session::PublicationDecision::new());
        let expected = fixture.expected.generation().unwrap().clone();
        let mut original = capture_original(&mut owner);
        owner.refuse_retirement(&mut original).unwrap();
        let Err((original, error)) = original.retire(fixture.generation.id) else {
            panic!("reopened originals cannot retire or issue another capability");
        };
        assert!(matches!(
            error,
            GenerationRetirementFenceError::ReopenAttempted
        ));
        assert!(original.dependency().same_prepared(expected.dependency()));
        assert!(matches!(
            original.pending_claims(),
            Err(GenerationRetirementFenceError::ReopenAttempted)
        ));
        assert!(expected.scope.admit_source().is_ok());
        let next = expected.dependency().fence().unwrap();
        let Err((original, error)) = original.retire(fixture.generation.id) else {
            panic!("the consumed original cannot settle a new retirement attempt");
        };
        assert!(matches!(
            error,
            GenerationRetirementFenceError::ReopenAttempted
        ));
        assert!(original.dependency().same_prepared(expected.dependency()));
        assert!(expected.scope.admit_source().is_err());
        assert!(next.retire(fixture.generation.id).is_ok());
    }

    #[test]
    fn retirement_cutoff_selection_loss_leaves_original_gate_unchanged() {
        let fixture = PublicationFixture::replacement(true);
        let mut owner = fixture.reserve(tidepool_runtime::session::PublicationDecision::new());
        let expected = fixture.expected.generation().unwrap().clone();
        drop(fixture.state.drain_retired());
        assert!(matches!(
            owner.fence_original(),
            super::super::ActorGenerationRetirementCutoff::Refused(_)
        ));
        assert!(expected.scope.admit_source().is_ok());
        drop(owner);
        assert!(fixture.state.is_retired());
    }

    #[test]
    fn retirement_refusal_settles_candidate_before_exact_original_reopen() {
        let fixture = PublicationFixture::replacement(true);
        let mut owner = fixture.reserve(tidepool_runtime::session::PublicationDecision::new());
        let expected = fixture.expected.generation().unwrap().clone();
        let mut original = capture_original(&mut owner);
        owner.refuse_retirement(&mut original).unwrap();
        assert!(Arc::ptr_eq(
            &fixture.state.current_generation().unwrap(),
            &expected
        ));
        assert!(expected.dependency().runtime_lease().admit_source().is_ok());
        assert!(fixture.generation.scope.admit_source().is_ok());
        assert!(matches!(
            original.pending_claims(),
            Err(GenerationRetirementFenceError::ReopenAttempted)
        ));
        assert!(owner.refuse_retirement(&mut original).is_err());
        drop(owner);
        assert!(Arc::ptr_eq(
            &fixture.state.current_generation().unwrap(),
            &expected
        ));
    }

    #[test]
    fn retirement_failed_candidate_settlement_keeps_original_fence_held() {
        let mut fixture = PublicationFixture::replacement(true);
        let mut owner = fixture.reserve(tidepool_runtime::session::PublicationDecision::new());
        let expected = fixture.expected.generation().unwrap().clone();
        let mut original = capture_original(&mut owner);
        drop(fixture.preparation.take());
        let error = owner.refuse_retirement(&mut original).unwrap_err();
        assert!(
            matches!(error, super::super::PublicationSettlementError::Retirement {
            stage: super::super::RetirementSettlementStage::Candidate,
            source,
        } if matches!(*source, super::super::PublicationSettlementError::OwnerUnavailable))
        );
        assert_eq!(original.pending_claims().unwrap(), 0);
        assert!(expected
            .dependency()
            .runtime_lease()
            .admit_source()
            .is_err());
        drop(owner);
        fixture.assert_candidate_unavailable();
    }

    #[test]
    fn retirement_unstarted_refusal_preserves_an_existing_original_fence() {
        let fixture = PublicationFixture::replacement(true);
        let mut owner = fixture.reserve(tidepool_runtime::session::PublicationDecision::new());
        let expected = fixture.expected.generation().unwrap().clone();
        let held_elsewhere = expected.dependency().fence().unwrap();
        assert!(matches!(
            owner.fence_original(),
            super::super::ActorGenerationRetirementCutoff::Refused(_)
        ));
        owner.refuse_unstarted().unwrap();
        assert!(Arc::ptr_eq(
            &fixture.state.current_generation().unwrap(),
            &expected
        ));
        assert!(expected.scope.admit_source().is_err());
        assert!(fixture.generation.scope.admit_source().is_ok());
        held_elsewhere.reopen().unwrap();
        assert!(expected.scope.admit_source().is_ok());
    }

    #[test]
    fn retirement_owner_loss_between_settlements_preserves_consumed_original_phase() {
        let mut fixture = PublicationFixture::replacement(true);
        let mut owner = fixture.reserve(tidepool_runtime::session::PublicationDecision::new());
        let expected = fixture.expected.generation().unwrap().clone();
        let mut original = capture_original(&mut owner);
        let (entered, started) = std::sync::mpsc::sync_channel(0);
        let (release, finish) = std::sync::mpsc::sync_channel(0);
        owner.settlement_probe = Some(Arc::new(super::super::PublicationSettlementProbe {
            entered,
            release: parking_lot::Mutex::new(finish),
            unwind: false,
        }));
        let preparation = fixture.preparation.take().unwrap();
        let target = fixture.generation.scope.clone();
        let closer = std::thread::spawn(move || {
            started
                .recv_timeout(std::time::Duration::from_secs(10))
                .unwrap();
            assert!(
                target.admit_source().is_ok(),
                "the candidate really settled first"
            );
            drop(preparation);
            release.send(()).unwrap();
        });
        let error = owner.refuse_retirement(&mut original).unwrap_err();
        closer.join().unwrap();
        assert!(
            matches!(error, super::super::PublicationSettlementError::Retirement {
            stage: super::super::RetirementSettlementStage::Original,
            source,
        } if matches!(*source, super::super::PublicationSettlementError::OwnerUnavailable))
        );
        assert!(matches!(
            original.pending_claims(),
            Err(GenerationRetirementFenceError::ReopenAttempted)
        ));
        assert!(expected
            .dependency()
            .runtime_lease()
            .admit_source()
            .is_err());
        assert!(owner.refuse_retirement(&mut original).is_err());
        drop(owner);
        assert!(fixture.state.current_generation().is_none());
        assert!(
            fixture.generation.scope.admit_source().is_ok(),
            "unselected settled candidate needs no invented rollback"
        );
    }

    #[test]
    fn retirement_terminal_clear_between_settlements_never_restores_original() {
        let fixture = PublicationFixture::replacement(true);
        let mut owner = fixture.reserve(tidepool_runtime::session::PublicationDecision::new());
        let expected = fixture.expected.generation().unwrap().clone();
        let mut original = capture_original(&mut owner);
        let (entered, started) = std::sync::mpsc::sync_channel(0);
        let (release, finish) = std::sync::mpsc::sync_channel(0);
        owner.settlement_probe = Some(Arc::new(super::super::PublicationSettlementProbe {
            entered,
            release: parking_lot::Mutex::new(finish),
            unwind: false,
        }));
        let state = fixture.state.clone();
        let clearer = std::thread::spawn(move || {
            started
                .recv_timeout(std::time::Duration::from_secs(10))
                .unwrap();
            drop(state.drain_retired());
            release.send(()).unwrap();
        });
        let error = owner.refuse_retirement(&mut original).unwrap_err();
        clearer.join().unwrap();
        assert!(
            matches!(error, super::super::PublicationSettlementError::Retirement {
            stage: super::super::RetirementSettlementStage::Original,
            source,
        } if matches!(*source, super::super::PublicationSettlementError::SelectionChanged))
        );
        assert!(matches!(
            original.pending_claims(),
            Err(GenerationRetirementFenceError::ReopenAttempted)
        ));
        drop(owner);
        assert!(matches!(
            &fixture.state.0.lock().availability,
            super::super::InstalledToolsAvailability::Retired
        ));
        assert!(expected.scope.admit_source().is_err());
    }

    #[test]
    fn retirement_unwind_after_candidate_settlement_keeps_original_held() {
        let fixture = PublicationFixture::replacement(true);
        let mut owner = fixture.reserve(tidepool_runtime::session::PublicationDecision::new());
        let expected = fixture.expected.generation().unwrap().clone();
        let mut original = capture_original(&mut owner);
        let (entered, started) = std::sync::mpsc::sync_channel(0);
        let (release, finish) = std::sync::mpsc::sync_channel(0);
        owner.settlement_probe = Some(Arc::new(super::super::PublicationSettlementProbe {
            entered,
            release: parking_lot::Mutex::new(finish),
            unwind: true,
        }));
        let observer = std::thread::spawn(move || {
            started
                .recv_timeout(std::time::Duration::from_secs(10))
                .unwrap();
            release.send(()).unwrap();
        });
        assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(
            || owner.refuse_retirement(&mut original)
        ))
        .is_err());
        observer.join().unwrap();
        assert_eq!(original.pending_claims().unwrap(), 0);
        assert!(expected.scope.admit_source().is_err());
        assert!(fixture.generation.scope.admit_source().is_ok());
        drop(owner);
        assert!(fixture.state.current_generation().is_none());
        assert!(expected.scope.admit_source().is_err());
    }

    #[test]
    fn retirement_body_refusal_retains_the_same_guard_until_both_sources_settle() {
        let fixture = PublicationFixture::replacement(true);
        let mut guard = fixture.reserve(tidepool_runtime::session::PublicationDecision::new());
        let expected = fixture.expected.generation().unwrap().clone();
        let attempt = guard.attempt.clone();
        let mut original = capture_original(&mut guard);
        let completion = super::super::PublicationBodyCompletion::Observed {
            guard,
            obligations: super::super::PublicationBodyObligations::Retained,
            outcome: Err(crate::ResidentActorWorkbenchError::InvocationCancelled(
                crate::WorkbenchCancellationCause::Unknown,
            )),
        }
        .for_retirement();
        let super::super::ActorGenerationPublicationSettlement::Unpublished(mut refusal) =
            completion
        else {
            panic!("observed unpublished work must retain its actual settlement owner");
        };
        assert!(Arc::ptr_eq(&attempt, &refusal.guard.attempt));
        assert!(matches!(
            refusal.outcome().as_ref(),
            Err(crate::ResidentActorWorkbenchError::InvocationCancelled(
                crate::WorkbenchCancellationCause::Unknown
            ))
        ));
        assert_eq!(
            refusal.observation(),
            super::super::ActorGenerationPublicationRefusalObservation::Failed {
                cause: super::super::ActorPublicationFailureCause::InvocationCancelled,
                execution: Some(tidepool_runtime::session::PreparedFailureKind::Cancelled),
                requires_recovery: false,
            }
        );
        assert!(expected.scope.admit_source().is_err());
        assert!(fixture.generation.scope.admit_source().is_err());
        refusal.refuse_retirement(&mut original).unwrap();
        assert!(Arc::ptr_eq(
            &fixture.state.current_generation().unwrap(),
            &expected
        ));
        assert!(expected.scope.admit_source().is_ok());
        assert!(fixture.generation.scope.admit_source().is_ok());
        drop(refusal);
        assert!(expected.scope.admit_source().is_ok());
    }

    #[test]
    fn retirement_source_restoration_preserves_independent_storage_failure() {
        use super::super::{
            ActorGenerationPublicationRefusalObservation as Observation,
            ActorPublicationFailureCause as Cause,
        };
        use tidepool_runtime::session::{ResidentError, SessionError, StoreError, StoreErrorKind};
        for kind in [
            StoreErrorKind::MissingDatabase,
            StoreErrorKind::Storage,
            StoreErrorKind::RecoveryRequired,
        ] {
            let fixture = PublicationFixture::replacement(true);
            let mut guard = fixture.reserve(tidepool_runtime::session::PublicationDecision::new());
            let mut original = capture_original(&mut guard);
            let error = crate::ResidentActorWorkbenchError::Resident(ResidentError::Session(
                SessionError::RecoveryStore(Box::new(StoreError {
                    path: "actual-owner-boundary-control.db".into(),
                    kind,
                    detail: "retained storage evidence".into(),
                })),
            ));
            let completion = super::super::PublicationBodyCompletion::Observed {
                guard,
                obligations: super::super::PublicationBodyObligations::Retained,
                outcome: Err(error),
            }
            .for_retirement();
            let super::super::ActorGenerationPublicationSettlement::Unpublished(mut refusal) =
                completion
            else {
                panic!("unpublished storage failure retains its actual source settlement owner");
            };
            let primary = refusal.outcome().clone();
            let observation = Observation::Failed {
                cause: Cause::RecoveryStore(kind),
                execution: None,
                requires_recovery: kind == StoreErrorKind::RecoveryRequired,
            };
            assert_eq!(refusal.observation(), observation);
            refusal.refuse_retirement(&mut original).unwrap();
            assert_eq!(refusal.observation(), observation);
            assert!(Arc::ptr_eq(&primary, refusal.outcome()));
            assert_eq!(
                refusal.observation().requires_recovery(),
                kind == StoreErrorKind::RecoveryRequired
            );
            assert!(fixture
                .expected
                .generation()
                .unwrap()
                .scope
                .admit_source()
                .is_ok());
            assert!(fixture.generation.scope.admit_source().is_ok());
            let Err(primary_error) = primary.as_ref() else {
                panic!("source restoration must preserve the actual primary failure");
            };
            assert!(primary_error
                .to_string()
                .contains("retained storage evidence"));
            let refusal = refusal
                .into_settled_diagnostic()
                .err()
                .expect("source restoration cannot settle unassessed storage work");
            assert!(Arc::ptr_eq(&primary, refusal.outcome()));
        }
    }

    #[test]
    fn typed_durable_refusal_keeps_refusal_control_and_unassessed_obligations() {
        use super::super::{
            ActorGenerationCommit, ActorGenerationPublicationIssue,
            ActorGenerationPublicationRefusalObservation as Observation,
            ActorPublicationFailureCause as Cause,
        };
        use tidepool_runtime::session::{SessionError, StoreError, StoreErrorKind};
        let fixture = PublicationFixture::replacement(true);
        let mut guard = fixture.reserve(tidepool_runtime::session::PublicationDecision::new());
        let mut original = capture_original(&mut guard);
        let completion = super::super::PublicationBodyCompletion::Observed {
            guard,
            obligations: super::super::PublicationBodyObligations::Retained,
            outcome: Ok(ActorGenerationCommit::Refused(
                ActorGenerationPublicationIssue::Durable(Box::new(SessionError::RecoveryStore(
                    Box::new(StoreError {
                        path: "typed-refusal-control.db".into(),
                        kind: StoreErrorKind::Storage,
                        detail: "actual typed storage cause".into(),
                    }),
                ))),
            )),
        }
        .for_retirement();
        let super::super::ActorGenerationPublicationSettlement::Unpublished(mut refusal) =
            completion
        else {
            panic!("a typed durable refusal retains the same unpublished owner");
        };
        let primary = refusal.outcome().clone();
        assert!(matches!(
            primary.as_ref(),
            Ok(ActorGenerationCommit::Refused(
                ActorGenerationPublicationIssue::Durable(_)
            ))
        ));
        assert_eq!(
            refusal.observation(),
            Observation::Failed {
                cause: Cause::RecoveryStore(StoreErrorKind::Storage),
                execution: None,
                requires_recovery: false,
            }
        );
        refusal.refuse_retirement(&mut original).unwrap();
        let refusal = refusal
            .into_settled_diagnostic()
            .err()
            .expect("a typed refusal is not a storage settlement receipt");
        assert!(Arc::ptr_eq(&primary, refusal.outcome()));
        let Ok(ActorGenerationCommit::Refused(reason)) = primary.as_ref() else {
            unreachable!()
        };
        assert!(reason.to_string().contains("actual typed storage cause"));
        assert!(reason.failure_diagnostic().is_some());
    }

    #[test]
    fn unconfirmed_durable_publication_retains_exact_storage_cause_and_uncertainty() {
        use super::super::{
            ActorGenerationCommit, ActorGenerationPublicationIssue, ActorPublicationFailureCause,
        };
        use tidepool_runtime::session::{SessionError, StoreError, StoreErrorKind};
        let fixture = PublicationFixture::replacement(true);
        let owner = fixture.reserve(tidepool_runtime::session::PublicationDecision::new());
        let error = Box::new(SessionError::RecoveryStore(Box::new(StoreError {
            path: "unconfirmed-owner-control.db".into(),
            kind: StoreErrorKind::RecoveryRequired,
            detail: "original storage uncertainty".into(),
        })));
        let original = std::ptr::from_ref(error.as_ref());
        let outcome = owner
            .complete(Ok(ActorGenerationCommit::Unconfirmed(
                ActorGenerationPublicationIssue::Durable(error),
            )))
            .unwrap();
        let ActorGenerationCommit::Unconfirmed(ActorGenerationPublicationIssue::Durable(error)) =
            &outcome
        else {
            panic!("actual uncertainty must keep its typed storage cause");
        };
        assert!(std::ptr::eq(error.as_ref(), original));
        assert!(fixture.state.current_generation().is_none());
        assert!(fixture.generation.scope.admit_source().is_err());
        let failure = outcome
            .into_initial_generation()
            .err()
            .expect("a typed unconfirmed outcome cannot finish startup");
        assert!(failure.failure_facts().requires_recovery);
        assert_eq!(
            failure.failure_facts().publication,
            ActorPublicationFailureCause::RecoveryStore(StoreErrorKind::RecoveryRequired)
        );
        let crate::ResidentActorWorkbenchError::PublicationSettlement { failure } = failure else {
            panic!("the independent publication uncertainty must remain explicit");
        };
        let Ok(ActorGenerationCommit::Unconfirmed(ActorGenerationPublicationIssue::Durable(error))) =
            failure.outcome.as_ref()
        else {
            unreachable!()
        };
        assert!(std::ptr::eq(error.as_ref(), original));
    }

    #[test]
    fn publication_observation_preserves_nested_source_and_storage_causes() {
        use super::super::ActorPublicationFailureCause as Cause;
        use tidepool_runtime::session::{ResidentError, SessionError, StoreError, StoreErrorKind};
        let source = tidepool_runtime::session::SourceAdmissionError::Unconfirmed {
            scope: tidepool_codegen::scope::ScopeId::ROOT,
            count: 2,
        };
        let error = crate::ResidentActorWorkbenchError::Resident(ResidentError::Run(
            tidepool_runtime::RuntimeError::SourceAdmission(source.clone()),
        ));
        assert_eq!(
            error.failure_facts().publication,
            Cause::SourceAdmission(source)
        );
        for kind in [
            StoreErrorKind::MissingDatabase,
            StoreErrorKind::Storage,
            StoreErrorKind::RecoveryRequired,
        ] {
            let error = crate::ResidentActorWorkbenchError::Delivered(ResidentError::Run(
                tidepool_runtime::RuntimeError::Session(SessionError::RecoveryStore(Box::new(
                    StoreError {
                        path: "nested-owner-boundary-control.db".into(),
                        kind,
                        detail: "nested storage evidence".into(),
                    },
                ))),
            ));
            assert_eq!(
                error.failure_facts().publication,
                Cause::RecoveryStore(kind)
            );
        }
    }

    #[test]
    fn publication_diagnostic_refusal_preserves_its_typed_cause() {
        let error = crate::ResidentActorWorkbenchError::OperationDiagnostic(
            crate::WorkbenchDiagnosticRefusal::InvocationChanged,
        );
        assert_eq!(
            error.failure_facts().publication,
            super::super::ActorPublicationFailureCause::OperationDiagnostic(
                crate::WorkbenchDiagnosticRefusal::InvocationChanged,
            )
        );
        assert!(!error.failure_facts().requires_recovery);
    }

    #[test]
    fn publication_recovery_requirement_survives_owned_error_wrappers() {
        use super::super::ActorPublicationFailureCause as Cause;
        use tidepool_runtime::session::{
            ResidentError, SessionError, StoreError, StoreErrorKind, StoreRefusal,
        };
        for kind in [StoreErrorKind::Storage, StoreErrorKind::RecoveryRequired] {
            for wrapper in 0..6 {
                let store = StoreError {
                    path: "wrapped-owner-boundary-control.db".into(),
                    kind,
                    detail: "wrapped storage evidence".into(),
                };
                let session = if wrapper == 5 {
                    SessionError::RecoveryStoreRefused(StoreRefusal::Storage(store))
                } else {
                    SessionError::RecoveryStore(Box::new(store))
                };
                let resident = match wrapper {
                    0 | 5 => ResidentError::Session(session),
                    1 => ResidentError::Run(tidepool_runtime::RuntimeError::Session(session)),
                    2 => ResidentError::ActivationInputConsumed {
                        binding: tidepool_repr::SessionVarId::from_extract(1),
                        source: Box::new(ResidentError::Session(session)),
                    },
                    3 => ResidentError::ActivationMountCommitted {
                        binding: tidepool_repr::SessionVarId::from_extract(1),
                        source: Box::new(ResidentError::Session(session)),
                    },
                    4 => ResidentError::ActivationMountCommitted {
                        binding: tidepool_repr::SessionVarId::from_extract(1),
                        source: Box::new(ResidentError::Run(
                            tidepool_runtime::RuntimeError::Session(session),
                        )),
                    },
                    _ => unreachable!(),
                };
                let error = crate::ResidentActorWorkbenchError::Resident(resident);
                assert_eq!(
                    error.failure_facts().publication,
                    Cause::RecoveryStore(kind)
                );
                assert_eq!(
                    error.failure_facts().requires_recovery,
                    kind == StoreErrorKind::RecoveryRequired
                );
            }
        }
    }

    #[test]
    fn retirement_body_refusal_failure_shares_primary_and_retains_original_fence() {
        let mut fixture = PublicationFixture::replacement(true);
        let mut guard = fixture.reserve(tidepool_runtime::session::PublicationDecision::new());
        let expected = fixture.expected.generation().unwrap().clone();
        let mut original = capture_original(&mut guard);
        let completion = super::super::PublicationBodyCompletion::Observed {
            guard,
            obligations: super::super::PublicationBodyObligations::Retained,
            outcome: Err(crate::ResidentActorWorkbenchError::InvocationCancelled(
                crate::WorkbenchCancellationCause::Unknown,
            )),
        }
        .for_retirement();
        let super::super::ActorGenerationPublicationSettlement::Unpublished(mut refusal) =
            completion
        else {
            panic!("the actual guard must survive body refusal");
        };
        let primary = refusal.outcome().clone();
        drop(fixture.preparation.take());
        let error = refusal.refuse_retirement(&mut original).unwrap_err();
        assert!(error.failure_facts().requires_recovery);
        assert_eq!(
            error.failure_facts().execution,
            Some(tidepool_runtime::session::PreparedFailureKind::Cancelled)
        );
        let crate::ResidentActorWorkbenchError::PublicationSettlement { failure } = error else {
            panic!("restoration failure must retain both causes");
        };
        assert!(Arc::ptr_eq(&primary, &failure.outcome));
        assert_eq!(original.pending_claims().unwrap(), 0);
        assert!(expected.scope.admit_source().is_err());
        drop(refusal);
        fixture.assert_candidate_unavailable();
    }

    #[test]
    fn retirement_unobserved_body_never_issues_a_refusal_continuation() {
        let fixture = PublicationFixture::replacement(true);
        let mut guard = fixture.reserve(tidepool_runtime::session::PublicationDecision::new());
        let _original = capture_original(&mut guard);
        let completion = super::super::PublicationBodyCompletion::Unobserved {
            guard,
            primary: crate::ResidentActorWorkbenchError::InvocationCancelled(
                crate::WorkbenchCancellationCause::Unknown,
            ),
        }
        .for_retirement();
        let super::super::ActorGenerationPublicationSettlement::Settled(outcome) = completion
        else {
            panic!("body observation loss cannot authorize restoration");
        };
        let Err(error) = outcome.as_ref() else {
            panic!("the body remains unconfirmed")
        };
        assert!(error.failure_facts().requires_recovery);
        assert_eq!(
            error.failure_facts().execution,
            Some(tidepool_runtime::session::PreparedFailureKind::Cancelled)
        );
        fixture.assert_candidate_unavailable();
    }

    #[test]
    fn retirement_observed_unconfirmed_body_never_issues_a_refusal_continuation() {
        let fixture = PublicationFixture::replacement(true);
        let mut guard = fixture.reserve(tidepool_runtime::session::PublicationDecision::new());
        let _original = capture_original(&mut guard);
        let completion = super::super::PublicationBodyCompletion::Observed {
            guard,
            obligations: super::super::PublicationBodyObligations::Retained,
            outcome: Ok(super::super::ActorGenerationCommit::Unconfirmed(
                "actual commit observation was lost".into(),
            )),
        }
        .for_retirement();
        let super::super::ActorGenerationPublicationSettlement::Settled(outcome) = completion
        else {
            panic!("unconfirmed physical publication cannot authorize restoration");
        };
        assert!(matches!(
            outcome.as_ref(),
            Ok(super::super::ActorGenerationCommit::Unconfirmed(_))
        ));
        fixture.assert_candidate_unavailable();
    }

    #[test]
    fn retirement_claimed_body_error_never_issues_a_refusal_continuation() {
        for published in [false, true] {
            for refused in [false, true] {
                let fixture = PublicationFixture::replacement(true);
                let decision = tidepool_runtime::session::PublicationDecision::new();
                let mut guard = fixture.reserve(decision.clone());
                let _original = capture_original(&mut guard);
                let claim = decision.claim_commit().unwrap();
                let pending_claim = if published {
                    claim.published();
                    None
                } else {
                    Some(claim)
                };
                let primary = if refused {
                    Ok(super::super::ActorGenerationCommit::Refused(
                        "body observed a refusal after claim".into(),
                    ))
                } else {
                    Err(crate::ResidentActorWorkbenchError::InvocationCancelled(
                        crate::WorkbenchCancellationCause::Unknown,
                    ))
                };
                let completion = super::super::PublicationBodyCompletion::Observed {
                    guard,
                    obligations: super::super::PublicationBodyObligations::Retained,
                    outcome: primary,
                }
                .for_retirement();
                let super::super::ActorGenerationPublicationSettlement::Settled(outcome) =
                    completion
                else {
                    panic!("a commit claim excludes known-unpublished restoration");
                };
                let Err(error) = outcome.as_ref() else {
                    panic!("the contradictory observed outcome retains uncertainty")
                };
                assert!(error.failure_facts().requires_recovery);
                assert_eq!(
                    error.failure_facts().execution,
                    if refused {
                        None
                    } else {
                        Some(tidepool_runtime::session::PreparedFailureKind::Cancelled)
                    }
                );
                let crate::ResidentActorWorkbenchError::PublicationSettlement { failure } = error
                else {
                    panic!("both causes remain typed")
                };
                assert!(matches!(
                    failure.settlement,
                    super::super::PublicationSettlementError::PublicationUnconfirmed
                ));
                assert!(
                    matches!(
                        failure.outcome.as_ref(),
                        Ok(super::super::ActorGenerationCommit::Refused(_))
                    ) == refused
                );
                fixture.assert_candidate_unavailable();
                drop(pending_claim);
            }
        }
    }

    #[test]
    fn publisher_failed_settlement_retains_external_prerequisite_and_primary_outcome() {
        for bootstrap in [true, false] {
            for visible in [true, false] {
                let mut fixture = if bootstrap {
                    PublicationFixture::with_prerequisite(true)
                } else {
                    PublicationFixture::replacement(true)
                };
                let owner = fixture.reserve(tidepool_runtime::session::PublicationDecision::new());
                let parent = fixture
                    .generation
                    .dependency()
                    .prerequisite()
                    .as_ref()
                    .unwrap()
                    .clone();
                let parent_fence = parent.runtime_lease().source_admission().fence().unwrap();
                assert_eq!(parent_fence.pending_claims(), 1);
                if visible {
                    assert!(owner
                        .visibility()
                        .unwrap()
                        .install(fixture.generation.clone()));
                }
                drop(fixture.preparation.take());
                let primary = if visible {
                    Ok(super::super::ActorGenerationCommit::Published {
                        generation: fixture.generation.clone(),
                        cancellation_pending: false,
                    })
                } else {
                    Err(crate::ResidentActorWorkbenchError::InvocationCancelled(
                        crate::WorkbenchCancellationCause::Unknown,
                    ))
                };
                let Err(error @ crate::ResidentActorWorkbenchError::PublicationSettlement { .. }) =
                    owner.complete(primary)
                else {
                    panic!("failed restoration must retain both outcomes")
                };
                assert!(error.failure_facts().requires_recovery);
                assert_eq!(
                    error.failure_facts().execution,
                    if visible {
                        None
                    } else {
                        Some(tidepool_runtime::session::PreparedFailureKind::Cancelled)
                    }
                );
                let crate::ResidentActorWorkbenchError::PublicationSettlement { failure } = error
                else {
                    unreachable!()
                };
                assert!(matches!(
                    failure.settlement,
                    super::super::PublicationSettlementError::OwnerUnavailable
                ));
                assert_eq!(parent_fence.pending_claims(), 1);
                assert_eq!(parent_fence.unconfirmed_claims(), 1);
                {
                    let state = fixture.state.0.lock();
                    assert!(
                        matches!(&state.availability,
                        super::super::InstalledToolsAvailability::GenerationUnavailable(_) if visible)
                            || matches!(&state.availability,
                        super::super::InstalledToolsAvailability::PublicationUnavailable(_) if !visible)
                    );
                }
                if let SourceDependency::World(world) = &fixture.source {
                    assert!(matches!(
                        world.0.state.lock().phase,
                        WorldPhase::Unavailable(_)
                    ));
                }
                fixture.assert_candidate_unavailable();
            }
        }
    }

    #[test]
    fn publisher_success_and_refusal_release_external_prerequisite_once() {
        for bootstrap in [true, false] {
            for visible in [true, false] {
                let fixture = if bootstrap {
                    PublicationFixture::with_prerequisite(true)
                } else {
                    PublicationFixture::replacement(true)
                };
                let mut owner =
                    fixture.reserve(tidepool_runtime::session::PublicationDecision::new());
                let parent = fixture
                    .generation
                    .dependency()
                    .prerequisite()
                    .as_ref()
                    .unwrap()
                    .clone();
                let parent_fence = parent.runtime_lease().source_admission().fence().unwrap();
                assert_eq!(parent_fence.pending_claims(), 1);
                if visible {
                    assert!(owner
                        .visibility()
                        .unwrap()
                        .install(fixture.generation.clone()));
                    owner.confirmed().unwrap();
                } else {
                    owner.refused().unwrap();
                }
                assert_eq!(parent_fence.pending_claims(), 0);
                assert_eq!(parent_fence.unconfirmed_claims(), 0);
                parent_fence
                    .reopen_with(parent.runtime_lease().original_source(), |reopen| {
                        reopen.commit();
                        Ok::<_, ()>(())
                    })
                    .unwrap()
                    .unwrap();
                assert!(fixture.state.snapshot_for_call().is_ok());
                fixture.source.claim().unwrap();
            }
        }
    }

    #[test]
    fn publisher_unwind_after_promotion_preserves_external_uncertainty() {
        for bootstrap in [true, false] {
            let fixture = if bootstrap {
                PublicationFixture::with_prerequisite(true)
            } else {
                PublicationFixture::replacement(true)
            };
            let mut owner = fixture.reserve(tidepool_runtime::session::PublicationDecision::new());
            assert!(owner
                .visibility()
                .unwrap()
                .install(fixture.generation.clone()));
            let parent = fixture
                .generation
                .dependency()
                .prerequisite()
                .as_ref()
                .unwrap()
                .clone();
            let parent_fence = parent.runtime_lease().source_admission().fence().unwrap();
            let (entered, observed) = std::sync::mpsc::sync_channel(0);
            let (release, released) = std::sync::mpsc::channel();
            owner.settlement_probe = Some(Arc::new(super::super::PublicationSettlementProbe {
                entered,
                release: parking_lot::Mutex::new(released),
                unwind: true,
            }));
            let settling = std::thread::spawn(move || {
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| owner.confirmed()))
            });
            observed
                .recv_timeout(std::time::Duration::from_secs(10))
                .unwrap();
            assert!(fixture.state.0.try_lock().is_none());
            release.send(()).unwrap();
            assert!(settling.join().unwrap().is_err());
            assert_eq!(parent_fence.pending_claims(), 1);
            assert_eq!(parent_fence.unconfirmed_claims(), 1);
            assert!(
                matches!(&fixture.state.0.lock().availability, super::super::InstalledToolsAvailability::GenerationUnavailable(selected) if Arc::ptr_eq(selected, &fixture.generation))
            );
            fixture.assert_candidate_unavailable();
        }
    }

    #[test]
    fn publisher_unobserved_body_and_uncertain_phase_preserve_primary_recovery_obligations() {
        for bootstrap in [true, false] {
            for body_observed in [true, false] {
                let fixture = if bootstrap {
                    PublicationFixture::with_prerequisite(true)
                } else {
                    PublicationFixture::replacement(true)
                };
                let decision = tidepool_runtime::session::PublicationDecision::new();
                let owner = fixture.reserve(decision.clone());
                let parent = fixture
                    .generation
                    .dependency()
                    .prerequisite()
                    .as_ref()
                    .unwrap()
                    .clone();
                let parent_fence = parent.runtime_lease().source_admission().fence().unwrap();
                let primary = crate::ResidentActorWorkbenchError::InvocationCancelled(
                    crate::WorkbenchCancellationCause::Unknown,
                );
                let error = if body_observed {
                    let _claim = decision.claim_commit().unwrap();
                    match owner.complete(Err(primary)) {
                        Err(error) => error,
                        Ok(_) => panic!("unconfirmed commit must not become ordinary cancellation"),
                    }
                } else {
                    owner.unobserved(primary)
                };
                assert!(error.failure_facts().requires_recovery);
                assert_eq!(
                    error.failure_facts().execution,
                    Some(tidepool_runtime::session::PreparedFailureKind::Cancelled)
                );
                let crate::ResidentActorWorkbenchError::PublicationSettlement { failure } = error
                else {
                    panic!("both facts remain owned")
                };
                assert!(matches!(
                    failure.outcome.as_ref(),
                    Err(crate::ResidentActorWorkbenchError::InvocationCancelled(
                        crate::WorkbenchCancellationCause::Unknown
                    ))
                ));
                assert!(
                    matches!(failure.settlement,
                    super::super::PublicationSettlementError::PublicationUnconfirmed if body_observed)
                        || matches!(failure.settlement, super::super::PublicationSettlementError::BodyUnobserved if !body_observed)
                );
                assert_eq!(parent_fence.pending_claims(), 1);
                assert_eq!(parent_fence.unconfirmed_claims(), 1);
                assert!(matches!(
                    fixture.state.0.lock().availability,
                    super::super::InstalledToolsAvailability::PublicationUnavailable(_)
                ));
            }
        }
    }

    #[test]
    fn publisher_repeated_world_fallback_retains_fence_and_uncertainty_once() {
        let fixture = PublicationFixture::with_prerequisite(true);
        let mut owner = fixture.reserve(tidepool_runtime::session::PublicationDecision::new());
        let SourceDependency::World(world) = &fixture.source else {
            unreachable!()
        };
        let parent = fixture
            .generation
            .dependency()
            .prerequisite()
            .as_ref()
            .unwrap()
            .clone();
        let parent_fence = parent.runtime_lease().source_admission().fence().unwrap();
        let super::super::ActorPublicationState::Armed(authority) = &mut owner.settlement else {
            unreachable!()
        };
        authority.unavailable(|| {});
        authority.unavailable(|| {});
        assert!(world.0.state.lock().uncertainty_fence.is_some());
        drop(owner);
        assert!(world.0.state.lock().uncertainty_fence.is_some());
        assert_eq!(parent_fence.pending_claims(), 1);
        assert_eq!(parent_fence.unconfirmed_claims(), 1);
        assert!(matches!(
            fixture.state.0.lock().availability,
            super::super::InstalledToolsAvailability::PublicationUnavailable(_)
        ));
    }

    #[test]
    fn publisher_terminal_clear_before_confirmation_never_reopens_retained_target() {
        for bootstrap in [true, false] {
            let fixture = if bootstrap {
                PublicationFixture::new()
            } else {
                PublicationFixture::after_confirmed_c()
            };
            let mut owner = fixture.reserve(tidepool_runtime::session::PublicationDecision::new());
            assert!(owner
                .visibility()
                .unwrap()
                .install(fixture.generation.clone()));
            drop(fixture.state.drain_retired());
            assert!(owner.confirmed().is_err());
            fixture.assert_candidate_unavailable();
        }
    }

    #[test]
    fn publisher_settlement_holds_installed_compare_through_gate_commit() {
        for bootstrap in [true, false] {
            let fixture = if bootstrap {
                PublicationFixture::new()
            } else {
                PublicationFixture::after_confirmed_c()
            };
            let mut owner = fixture.reserve(tidepool_runtime::session::PublicationDecision::new());
            assert!(owner
                .visibility()
                .unwrap()
                .install(fixture.generation.clone()));
            let (entered, observed) = std::sync::mpsc::sync_channel(0);
            let (release, released) = std::sync::mpsc::channel();
            owner.settlement_probe = Some(Arc::new(super::super::PublicationSettlementProbe {
                entered,
                release: parking_lot::Mutex::new(released),
                unwind: false,
            }));
            let settling = std::thread::spawn(move || owner.confirmed());
            observed
                .recv_timeout(std::time::Duration::from_secs(10))
                .unwrap();
            // This observation occurs in the actual publisher callback, after
            // selection but before the same borrowed gate token commits.
            assert!(fixture.state.0.try_lock().is_none());
            let state = fixture.state.clone();
            let (clearing, started) = std::sync::mpsc::sync_channel(0);
            let clear = std::thread::spawn(move || {
                clearing.send(()).unwrap();
                drop(state.drain_retired());
            });
            started
                .recv_timeout(std::time::Duration::from_secs(10))
                .unwrap();
            release.send(()).unwrap();
            settling.join().unwrap().unwrap();
            clear.join().unwrap();
            assert!(fixture.state.snapshot_for_call().is_err());
        }
    }

    #[test]
    fn terminal_drain_racing_republication_never_repopulates() {
        // A bootstrap world can begin only one publication and is Bound after
        // its first install, so the contested republication is a generation
        // replacement. Bootstrap refusal after retirement is covered below.
        {
            let fixture = PublicationFixture::after_confirmed_c();
            let mut owner = fixture.reserve(tidepool_runtime::session::PublicationDecision::new());
            assert!(owner
                .visibility()
                .unwrap()
                .install(fixture.generation.clone()));
            let (entered, observed) = std::sync::mpsc::sync_channel(0);
            let (release, released) = std::sync::mpsc::channel();
            owner.settlement_probe = Some(Arc::new(super::super::PublicationSettlementProbe {
                entered,
                release: parking_lot::Mutex::new(released),
                unwind: false,
            }));
            let settling = std::thread::spawn(move || owner.confirmed());
            observed
                .recv_timeout(std::time::Duration::from_secs(10))
                .unwrap();

            let drain_state = fixture.state.clone();
            let (draining, drain_started) = std::sync::mpsc::sync_channel(0);
            let drain = std::thread::spawn(move || {
                draining.send(()).unwrap();
                drop(drain_state.drain_retired());
            });
            drain_started
                .recv_timeout(std::time::Duration::from_secs(10))
                .unwrap();

            let republish_state = fixture.state.clone();
            let expected = fixture.expected.clone();
            let generation = fixture.generation.clone();
            let dependency = fixture.generation.dependency().clone();
            let source = fixture.source.clone();
            let preparation = fixture.preparation.as_ref().unwrap().client();
            let (republishing, republish_started) = std::sync::mpsc::sync_channel(0);
            let republish = std::thread::spawn(move || {
                republishing.send(()).unwrap();
                let owner = super::super::ActorPublicationGuard::reserve(
                    republish_state,
                    expected,
                    dependency,
                    &source,
                    tidepool_runtime::session::PublicationDecision::new(),
                    super::super::ActorPublicationOwner::Preparation(preparation),
                )
                .unwrap();
                if let Some(owner) = &owner {
                    owner.visibility().unwrap().install(generation);
                }
                owner
            });
            republish_started
                .recv_timeout(std::time::Duration::from_secs(10))
                .unwrap();

            // Both terminal drain and republication wait on the settlement
            // owner's installation lock. Exactly one ordering wins, but the
            // terminal transition must dominate either outcome.
            release.send(()).unwrap();
            settling.join().unwrap().unwrap();
            drain.join().unwrap();
            if let Some(mut owner) = republish.join().unwrap() {
                assert!(
                    owner.confirmed().is_err(),
                    "a late publisher must not confirm after terminal drain"
                );
            }
            assert!(fixture.state.is_retired());
            assert!(fixture.state.snapshot_for_call().is_err());
            fixture.assert_candidate_unavailable();
        }
    }

    #[test]
    fn terminal_drain_refuses_bootstrap_reinstall_into_retired_state() {
        let fixture = PublicationFixture::new();
        drop(fixture.state.drain_retired());
        assert!(fixture.state.is_retired());
        assert_eq!(
            fixture.state.install_bootstrap(
                super::super::BootstrapExpectation::Empty,
                fixture.generation.installation.clone(),
            ),
            Err(super::super::BootstrapInstallationError::Retired)
        );
        assert!(fixture.state.snapshot_for_call().is_err());
        assert!(fixture.state.current_generation().is_none());
    }

    #[test]
    fn publisher_closed_actual_preparation_owner_prevents_confirmation_and_refusal_reopen() {
        for confirmed in [true, false] {
            let mut fixture = PublicationFixture::new();
            let mut owner = fixture.reserve(tidepool_runtime::session::PublicationDecision::new());
            if confirmed {
                assert!(owner
                    .visibility()
                    .unwrap()
                    .install(fixture.generation.clone()));
            }
            drop(fixture.preparation.take());
            if confirmed {
                assert!(owner.confirmed().is_err());
            } else {
                assert!(owner.refused().is_err());
            }
            fixture.assert_candidate_unavailable();
        }
    }

    #[test]
    fn publisher_terminal_clear_before_refusal_does_not_restore_bootstrap_aliases() {
        let fixture = PublicationFixture::new();
        let owner = fixture.reserve(tidepool_runtime::session::PublicationDecision::new());
        drop(fixture.state.drain_retired());
        assert!(owner.refused().is_err());
        assert!(fixture.source.claim().is_err());
        fixture.assert_candidate_unavailable();
    }

    #[test]
    fn publisher_confirmation_rejects_new_prerequisite_uncertainty() {
        for bootstrap in [true, false] {
            let fixture = if bootstrap {
                PublicationFixture::with_prerequisite(true)
            } else {
                PublicationFixture::replacement(true)
            };
            let parent = fixture
                .generation
                .dependency()
                .prerequisite()
                .as_ref()
                .unwrap();
            let independent = parent.runtime_lease().admit_source().unwrap();
            let mut owner = fixture.reserve(tidepool_runtime::session::PublicationDecision::new());
            assert!(owner
                .visibility()
                .unwrap()
                .install(fixture.generation.clone()));
            independent.retain_unconfirmed();
            assert!(matches!(
                owner.confirmed(),
                Err(super::super::PublicationSettlementError::Source(
                    GenerationAdmissionError::Unconfirmed { .. }
                ))
            ));
            assert!(fixture.state.current_generation().is_none());
            assert!(fixture.generation.scope.admit_source().is_err());
        }
    }

    #[test]
    fn publisher_confirmation_keeps_earned_fenced_prerequisite_valid() {
        for bootstrap in [true, false] {
            let fixture = if bootstrap {
                PublicationFixture::with_prerequisite(true)
            } else {
                PublicationFixture::replacement(true)
            };
            let parent = fixture
                .generation
                .dependency()
                .prerequisite()
                .as_ref()
                .unwrap();
            let mut owner = fixture.reserve(tidepool_runtime::session::PublicationDecision::new());
            let parent_fence = parent.published_generation().fence().unwrap();
            assert!(parent_fence.pending_claims() > 0);
            assert!(owner
                .visibility()
                .unwrap()
                .install(fixture.generation.clone()));
            owner.confirmed().unwrap();
            assert!(Arc::ptr_eq(
                &fixture.state.current_generation().unwrap(),
                &fixture.generation
            ));
            assert_eq!(parent_fence.pending_claims(), 0);
            parent_fence.reopen().unwrap();
            assert!(fixture.generation.scope.admit_source().is_ok());
        }
    }

    #[test]
    fn publisher_refusal_can_restore_own_source_with_uncertain_prerequisite() {
        for bootstrap in [true, false] {
            let fixture = if bootstrap {
                PublicationFixture::with_prerequisite(true)
            } else {
                PublicationFixture::replacement(true)
            };
            let parent = fixture
                .generation
                .dependency()
                .prerequisite()
                .as_ref()
                .unwrap();
            let independent = parent.runtime_lease().admit_source().unwrap();
            let owner = fixture.reserve(tidepool_runtime::session::PublicationDecision::new());
            independent.retain_unconfirmed();
            owner.refused().unwrap();
            // The target was reopened, but its uncertain ancestor still blocks
            // fresh source work. Own rollback must not clear that obligation.
            let fence = fixture
                .generation
                .scope
                .source_admission()
                .fence_if_idle()
                .unwrap();
            assert!(fixture.generation.scope.admit_source().is_err());
            fence
                .reopen_with(fixture.generation.scope.original_source(), |reopen| {
                    reopen.commit();
                    Ok::<_, ()>(())
                })
                .unwrap()
                .unwrap();
            assert!(parent.runtime_lease().admit_source().is_err());
        }
    }

    #[test]
    fn publisher_busy_target_refuses_without_fencing_original_admission() {
        let fixture = PublicationFixture::new();
        let claim = fixture.generation.scope.admit_source().unwrap();
        let result = super::super::ActorPublicationGuard::reserve(
            fixture.state.clone(),
            fixture.expected.clone(),
            fixture.generation.dependency().clone(),
            &fixture.source,
            tidepool_runtime::session::PublicationDecision::new(),
            super::super::ActorPublicationOwner::Preparation(
                fixture.preparation.as_ref().unwrap().client(),
            ),
        );
        assert!(matches!(
            result,
            Err(crate::ResidentActorWorkbenchError::SourceAdmission(
                GenerationAdmissionError::BootstrapBusy {
                    claims: 1,
                    unconfirmed: 0
                }
            ))
        ));
        assert!(fixture.state.snapshot_for_call().is_ok());
        fixture.source.claim().unwrap();
        drop(claim);
        let owner = fixture.reserve(tidepool_runtime::session::PublicationDecision::new());
        owner.refused().unwrap();
        fixture.source.claim().unwrap();
    }

    #[tokio::test]
    async fn publisher_replacement_visibility_waits_for_ack_before_selection_and_source() {
        let fixture = PublicationFixture::after_confirmed_c();
        // D is a real new canonical scope, not bootstrap C's already-owned fence.
        assert!(!fixture
            .generation
            .dependency()
            .depends_on(fixture.source.generation().unwrap()));
        let retained_d = fixture.generation.installation.source_dependency().clone();
        drop(retained_d.claim().unwrap());
        let owner = fixture.reserve(tidepool_runtime::session::PublicationDecision::new());
        fixture.assert_candidate_unavailable();
        assert!(owner
            .visibility()
            .unwrap()
            .install(fixture.generation.clone()));
        // Visibility records actual D while the actual ACK owner has not completed.
        fixture.assert_candidate_unavailable();
        let outcome = owner.complete(Ok(super::super::ActorGenerationCommit::Published {
            generation: fixture.generation.clone(),
            cancellation_pending: false,
        }));
        assert!(matches!(
            &outcome,
            Ok(super::super::ActorGenerationCommit::Published { .. })
        ));
        assert!(Arc::ptr_eq(
            &fixture.state.current_generation().unwrap(),
            &fixture.generation
        ));
        drop(retained_d.claim().unwrap());
        crate::local_actor::run_control::assert_confirmed_publication_notifies_once(&outcome).await;
    }

    #[test]
    fn publisher_replacement_unknown_after_visibility_never_opens_retained_d() {
        let fixture = PublicationFixture::after_confirmed_c();
        let retained_d = fixture.generation.installation.source_dependency().clone();
        let owner = fixture.reserve(tidepool_runtime::session::PublicationDecision::new());
        assert!(owner
            .visibility()
            .unwrap()
            .install(fixture.generation.clone()));
        fixture.assert_candidate_unavailable();
        assert!(matches!(
            owner.complete(Ok(super::super::ActorGenerationCommit::Unconfirmed(
                "post-visible acknowledgement unavailable".into()
            ))),
            Ok(super::super::ActorGenerationCommit::Unconfirmed(_))
        ));
        fixture.assert_candidate_unavailable();
        assert!(retained_d.claim().is_err());
        assert!(
            matches!(&fixture.state.0.lock().availability, super::super::InstalledToolsAvailability::GenerationUnavailable(selected)
            if Arc::ptr_eq(selected, &fixture.generation))
        );
    }

    #[test]
    fn publisher_cancel_after_current_check_keeps_late_visibility_unavailable() {
        let fixture = PublicationFixture::new();
        let decision = tidepool_runtime::session::PublicationDecision::new();
        let owner = fixture.reserve(decision.clone());
        let visibility = owner.visibility().unwrap();
        let (checked, checked_rx) = std::sync::mpsc::sync_channel(0);
        let release = Arc::new(std::sync::Barrier::new(2));
        let callback_release = release.clone();
        let generation = fixture.generation.clone();
        let callback = std::thread::spawn(move || {
            assert!(visibility.is_current());
            checked.send(()).unwrap();
            callback_release.wait();
            visibility.install(generation)
        });
        checked_rx.recv().unwrap();
        drop(owner); // The async owner can disappear while native visibility is pending.
        fixture.assert_unavailable();
        assert!(decision.claim_commit().is_none());
        release.wait();
        assert!(!callback.join().unwrap());
        fixture.assert_unavailable();
        assert!(
            matches!(&fixture.state.0.lock().availability, super::super::InstalledToolsAvailability::GenerationUnavailable(selected)
            if Arc::ptr_eq(selected, &fixture.generation))
        );
    }

    #[test]
    fn publisher_cancel_after_visibility_retires_both_operational_views() {
        let fixture = PublicationFixture::new();
        let owner = fixture.reserve(tidepool_runtime::session::PublicationDecision::new());
        let visibility = owner.visibility().unwrap();
        let generation = fixture.generation.clone();
        let (visible, visible_rx) = std::sync::mpsc::sync_channel(0);
        let callback = std::thread::spawn(move || {
            assert!(visibility.install(generation));
            visible.send(()).unwrap();
        });
        visible_rx.recv().unwrap();
        drop(owner);
        callback.join().unwrap();
        fixture.assert_unavailable();
        assert!(
            matches!(&fixture.state.0.lock().availability, super::super::InstalledToolsAvailability::GenerationUnavailable(selected)
            if Arc::ptr_eq(selected, &fixture.generation))
        );
    }

    #[test]
    fn publisher_refusal_retry_rejects_stale_visibility_attempt() {
        let fixture = PublicationFixture::new();
        let owner = fixture.reserve(tidepool_runtime::session::PublicationDecision::new());
        let stale = owner.visibility().unwrap();
        assert!(matches!(
            owner.complete(Ok(super::super::ActorGenerationCommit::Refused(
                "known precommit refusal".into()
            ))),
            Ok(super::super::ActorGenerationCommit::Refused(_))
        ));
        drop(fixture.source.claim().unwrap());
        assert!(fixture.state.snapshot_for_call().is_ok());
        let mut retry = fixture.reserve(tidepool_runtime::session::PublicationDecision::new());
        assert!(!stale.install(fixture.generation.clone()));
        assert!(retry.visibility().unwrap().is_current());
        assert!(retry
            .visibility()
            .unwrap()
            .install(fixture.generation.clone()));
        retry.confirmed().unwrap();
        drop(fixture.source.claim().unwrap());
        assert!(Arc::ptr_eq(
            &fixture.state.current_generation().unwrap(),
            &fixture.generation
        ));
    }

    #[test]
    fn publisher_completed_error_needs_no_commit_proof_and_setup_panic_stays_closed() {
        for mode in 0..3 {
            let fixture = PublicationFixture::new();
            let decision = tidepool_runtime::session::PublicationDecision::new();
            let owner = fixture.reserve(decision.clone());
            if mode == 0 {
                assert!(owner
                    .complete(Err(crate::ResidentActorWorkbenchError::ActorProtocol(
                        "body precommit error".into()
                    )))
                    .is_err());
                drop(fixture.source.claim().unwrap());
                assert!(fixture.state.snapshot_for_call().is_ok());
            } else if mode == 1 {
                let claim = decision.claim_commit().unwrap();
                assert!(owner
                    .complete(Err(crate::ResidentActorWorkbenchError::ActorProtocol(
                        "unknown after claim".into()
                    )))
                    .is_err());
                fixture.assert_unavailable();
                drop(claim);
            } else {
                let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
                    let _owner = owner;
                    panic!("setup or body did not return a completed result");
                }));
                assert!(panic.is_err());
                fixture.assert_unavailable();
            }
        }
    }

    thread_local! {
        pub(super) static BOOTSTRAP_SCOPE_SELECTED: std::cell::Cell<Option<Box<dyn FnOnce()>>> =
            const { std::cell::Cell::new(None) };
    }

    #[test]
    fn scope_adoption_prevents_reservation_under_the_ancestor_alone() {
        let mut history = History::new();
        let root = generation(&mut history, NotebookGenerationId::INITIAL, None);
        let world = BootstrapWorld::new(Some(root.clone().into()));
        let alias = SourceDependency::World(world.clone());
        let placement = history.session.mint_isolated_scope();
        let adopted = history
            .session
            .adopt_initial_notebook_scope_with_source(placement, Some(root.runtime_lease().clone()))
            .unwrap();
        BOOTSTRAP_SCOPE_SELECTED.set(Some(Box::new(move || {
            assert!(world.0.state.try_lock().is_some());
            world.adopt_scope(adopted).unwrap();
        })));
        let mut committed = false;
        assert!(matches!(
            alias.with_open_admission(|| committed = true),
            Err(GenerationAdmissionError::StaleSourceLease)
        ));
        assert!(!committed);
        alias.with_open_admission(|| committed = true).unwrap();
        assert!(committed);
    }

    #[test]
    fn first_publication_can_finish_while_a_source_reservation_is_entering_its_gate() {
        use std::sync::mpsc;
        use std::time::Duration;
        let mut history = History::new();
        let first = generation(&mut history, NotebookGenerationId::INITIAL, None);
        let world = BootstrapWorld::new(None);
        world.adopt_scope(first.runtime_lease().clone()).unwrap();
        let alias = SourceDependency::World(world.clone());

        let (selected, selecting) = mpsc::sync_channel(0);
        let (resume, paused) = mpsc::channel();
        let (committed, effects) = mpsc::channel();
        let entrant = {
            let alias = alias.clone();
            let committed = committed.clone();
            std::thread::spawn(move || {
                BOOTSTRAP_SCOPE_SELECTED.set(Some(Box::new(move || {
                    selected.send(()).unwrap();
                    paused.recv_timeout(Duration::from_secs(10)).unwrap();
                })));
                alias.with_open_admission(|| committed.send("before publication").unwrap())
            })
        };
        selecting.recv_timeout(Duration::from_secs(10)).unwrap();
        let (reserved, publisher) = mpsc::channel();
        let publishing = {
            let first = first.clone();
            std::thread::spawn(move || reserved.send(world.begin_publication(&first)).unwrap())
        };
        let mut publication = publisher
            .recv_timeout(Duration::from_secs(10))
            .unwrap()
            .unwrap();
        resume.send(()).unwrap();
        assert!(matches!(
            entrant.join().unwrap(),
            Err(GenerationAdmissionError::Closed { scope, .. }) if scope == first.runtime_lease().scope()
        ));
        assert!(matches!(effects.try_recv(), Err(mpsc::TryRecvError::Empty)));
        publication.visible(&first);
        publication.confirmed();
        alias
            .with_open_admission(|| committed.send("after publication").unwrap())
            .unwrap();
        assert_eq!(effects.try_recv().unwrap(), "after publication");
        publishing.join().unwrap();
    }

    #[test]
    fn first_visible_world_closes_old_alias_after_replacement() {
        let mut session = History::new();
        let world = BootstrapWorld::new(None);
        let alias = SourceDependency::World(world.clone());
        let first = generation(&mut session, NotebookGenerationId::INITIAL, None);
        world.adopt_scope(first.0.scope.clone()).unwrap();
        // Preparing and discarding a candidate does not bind or fence aliases.
        drop(alias.claim().unwrap());
        let mut publication = world.begin_publication(&first).unwrap();
        assert!(alias.claim().is_err());
        publication.visible(&first);
        publication.confirmed();
        assert!(alias
            .claim_child_prerequisite(None)
            .unwrap()
            .1
            .published_generation()
            .same_owner(&first));
        let next = generation(
            &mut session,
            first.generation().next().unwrap(),
            first.prerequisite().clone(),
        );
        assert!(!next.depends_on(&first));
        assert!(first.fence().unwrap().retire(next.generation()).is_ok());
        assert!(alias.claim().is_err());
        drop(SourceDependency::Generation(next).claim().unwrap());
    }

    #[test]
    fn bootstrap_claim_and_unknown_end_prevent_publication_cutoff() {
        let mut session = History::new();
        let world = BootstrapWorld::new(None);
        let alias = SourceDependency::World(world.clone());
        let first = generation(&mut session, NotebookGenerationId::INITIAL, None);
        world.adopt_scope(first.0.scope.clone()).unwrap();
        let claim = alias.claim().unwrap();
        assert!(matches!(
            world.begin_publication(&first),
            Err(GenerationAdmissionError::BootstrapBusy { claims: 1, .. })
        ));
        drop(claim);
        let checkout = alias.claim().unwrap();
        assert!(world.begin_publication(&first).is_err());
        drop(checkout);
        alias.claim().unwrap().retain_unconfirmed();
        assert!(matches!(
            world.begin_publication(&first),
            Err(GenerationAdmissionError::BootstrapBusy { unconfirmed: 1, .. })
        ));
        assert!(alias.claim().is_err());
    }

    #[test]
    fn known_unpublished_retry_and_unknown_publication_are_distinct() {
        let mut session = History::new();
        let world = BootstrapWorld::new(None);
        let alias = SourceDependency::World(world.clone());
        let first = generation(&mut session, NotebookGenerationId::INITIAL, None);
        world.adopt_scope(first.0.scope.clone()).unwrap();
        world.begin_publication(&first).unwrap().refused();
        drop(alias.claim().unwrap());
        let different = GenerationDependency::new(
            first.actor(),
            first.generation().next().unwrap(),
            crate::CheckpointSourceLayer::default(),
            &first.0.scope,
            None,
        );
        drop(world.begin_publication(&different).unwrap());
        assert!(alias.claim().is_err());
        assert!(world.begin_publication(&first).is_err());
        let state = world.0.state.lock();
        assert!(
            matches!(&state.phase, WorldPhase::Unavailable(retained) if retained.same_owner(&different))
        );
    }

    #[test]
    fn typed_bootstrap_alias_tracks_child_while_parent_stays_open() {
        let mut session = History::new();
        let parent = generation(&mut session, NotebookGenerationId::INITIAL, None);
        let world = BootstrapWorld::new(Some(parent.clone().into()));
        let alias = SourceDependency::World(world.clone());
        let child = generation(
            &mut session,
            NotebookGenerationId::INITIAL,
            world.prerequisite().clone(),
        );
        world.adopt_scope(child.0.scope.clone()).unwrap();
        let checkout = alias.claim().unwrap();
        assert!(world.begin_publication(&child).is_err());
        assert_eq!(parent.fence().unwrap().pending_claims(), 1);
        drop(checkout);
        // A separate control owner is used below because dropping an affine
        // fence intentionally does not reopen the owner above.
        let parent = generation(&mut session, NotebookGenerationId::INITIAL, None);
        let world = BootstrapWorld::new(Some(parent.clone().into()));
        let alias = SourceDependency::World(world.clone());
        let child = generation(
            &mut session,
            NotebookGenerationId::INITIAL,
            world.prerequisite().clone(),
        );
        world.adopt_scope(child.0.scope.clone()).unwrap();
        let mut publication = world.begin_publication(&child).unwrap();
        publication.visible(&child);
        publication.confirmed();
        let next = generation(
            &mut session,
            child.generation().next().unwrap(),
            child.prerequisite().clone(),
        );
        assert!(child.fence().unwrap().retire(next.generation()).is_ok());
        assert!(alias.claim().is_err());
        assert!(alias.depends_on(&child));
        assert!(alias.with_open_admission(|| ()).is_err());
        drop(SourceDependency::Generation(parent).claim().unwrap());
        drop(SourceDependency::Generation(next).claim().unwrap());
    }

    #[test]
    fn typed_initial_publication_retains_external_claim_through_visibility() {
        let mut session = History::new();
        let parent = generation(&mut session, NotebookGenerationId::INITIAL, None);
        let world = BootstrapWorld::new(Some(parent.clone().into()));
        let child = generation(
            &mut session,
            NotebookGenerationId::INITIAL,
            world.prerequisite().clone(),
        );
        world.adopt_scope(child.0.scope.clone()).unwrap();
        let mut publication = world.begin_publication(&child).unwrap();
        let fence = parent.fence().unwrap();
        assert_eq!(fence.pending_claims(), 1);
        publication.visible(&child);
        publication.confirmed();
        assert_eq!(fence.pending_claims(), 0);
        assert!(SourceDependency::World(world).claim().is_err());
        let late_world = BootstrapWorld::new(Some(parent.into()));
        assert!(late_world.begin_publication(&child).is_err());
    }

    #[tokio::test]
    async fn actual_compiler_ticket_retains_uncertainty_at_generation_fence() {
        let mut session = History::new();
        let dependency = generation(&mut session, NotebookGenerationId::INITIAL, None);
        let services = crate::capabilities::WorkbenchServices::new();
        let scope = services
            .with_compiler_owner(super::super::CompilerCloseOwner::ActorLifecycle(
                crate::RetainedActorExit::new(),
            ))
            .with_source_dependency(&SourceDependency::Generation(dependency.clone()));
        let ticket = scope.admit_work().unwrap();
        let fence = dependency.fence().unwrap();
        assert_eq!(fence.pending_claims(), 1);
        ticket.run(|close| {
            close(tidepool_runtime::CompilerTransactionClose::Unconfirmed(
                tidepool_extract_cmd::CompilerTransactionCloseEvidence::new(
                    tidepool_extract_cmd::CompilerTransactionCloseReason::Cancelled,
                    tidepool_extract_cmd::CompilerTransactionRetirement::DaemonUnobserved {
                        disconnect: None,
                    },
                ),
            ))
        });
        assert!(matches!(
            fence.wait_for_claims().await,
            Err(GenerationAdmissionError::Unconfirmed { .. })
        ));
        assert!(fence.reopen().is_err());
        assert!(scope.admit_work().is_err());
    }

    #[test]
    fn source_callback_keeps_dependency_without_generation_metadata() {
        let mut session = History::new();
        let dependency = generation(&mut session, NotebookGenerationId::INITIAL, None);
        let actor = crate::ActorRef::first(crate::ActorId(71));
        let placement = crate::ActorPlacement {
            session: tidepool_repr::SessionId(71),
            resource_scope: tidepool_codegen::suspension::RealmId::ROOT,
            lexical_scope: tidepool_codegen::scope::ScopeId::ROOT,
        };
        let context = crate::ActorDescriptor::new("source", placement)
            .with_source_dependency(SourceDependency::Generation(dependency.clone()))
            .session_context(actor);
        let from_context =
            crate::request::sources::CallbackExecution::from_context(context.clone());
        let execution = crate::request::sources::CallbackExecution {
            context,
            snapshot: Some(super::super::ActorRequestSnapshot::SourceCallback(
                super::super::InstalledToolLease::source_callback_custody(
                    actor,
                    crate::CheckpointSourceLayer::default(),
                    SourceDependency::Generation(dependency.clone()),
                ),
            )),
            scope: None,
        };
        assert!(execution.snapshot.as_ref().unwrap().generation().is_none());
        assert!(execution
            .source_dependency()
            .generation()
            .unwrap()
            .same_owner(&dependency));
        dependency.fence().unwrap();
        assert!(execution.admit_activation().is_err());
        assert!(from_context.admit_activation().is_err());
        assert!(execution
            .activation_context()
            .source_dependency()
            .claim()
            .is_err());
    }

    #[test]
    fn child_generation_publication_preserves_external_parent_only() {
        let mut session = History::new();
        let parent = generation(&mut session, NotebookGenerationId::INITIAL, None);
        let child = generation(
            &mut session,
            NotebookGenerationId::INITIAL,
            Some(parent.clone().into()),
        );
        let next = generation(
            &mut session,
            child.generation().next().unwrap(),
            child.prerequisite().clone(),
        );
        assert!(next.depends_on(&parent));
        assert!(!next.depends_on(&child));
        assert!(Arc::ptr_eq(
            &child.runtime_lease().prerequisites()[0],
            parent.runtime_lease()
        ));
        assert!(Arc::ptr_eq(
            &next.runtime_lease().prerequisites()[0],
            parent.runtime_lease()
        ));
        let imported = generation(
            &mut session,
            NotebookGenerationId::INITIAL,
            Some(child.clone().into()),
        );
        assert!(Arc::ptr_eq(
            &imported.runtime_lease().prerequisites()[0],
            child.runtime_lease()
        ));
        assert!(imported.depends_on(&parent) && imported.depends_on(&child));
        let independent = generation(&mut session, NotebookGenerationId::INITIAL, None);
        parent.fence().unwrap();
        assert!(SourceDependency::Generation(next).claim().is_err());
        drop(SourceDependency::Generation(independent).claim().unwrap());
        assert!(SourceDependency::World(BootstrapWorld::new(None))
            .claim_child_prerequisite(None)
            .is_err());
    }

    #[test]
    fn typed_descendants_retain_an_unpublished_record_actors_source_scope() {
        let mut history = History::new();
        let root = generation(&mut history, NotebookGenerationId::INITIAL, None);
        let record = BootstrapWorld::new(Some(root.clone().into()));
        let source = SourceDependency::World(record.clone());
        assert!(matches!(
            source.claim_child_prerequisite(None),
            Err(GenerationAdmissionError::BootstrapUnavailable)
        ));
        let placement = history.session.mint_isolated_scope();
        let record_scope = history
            .session
            .adopt_initial_notebook_scope_with_source(placement, Some(root.runtime_lease().clone()))
            .unwrap();
        record.adopt_scope(record_scope.clone()).unwrap();
        let (claim, prerequisite) = source.claim_child_prerequisite(None).unwrap();
        let nested = generation(
            &mut history,
            NotebookGenerationId::INITIAL,
            Some(prerequisite),
        );
        drop(claim);
        let replacement = generation(
            &mut history,
            nested.generation().next().unwrap(),
            nested.prerequisite().clone(),
        );
        for generation in [&nested, &replacement] {
            assert!(Arc::ptr_eq(
                &generation.runtime_lease().prerequisites()[0],
                &record_scope
            ));
            assert!(generation.depends_on(&root));
            drop(generation.runtime_lease().admit_source().unwrap());
        }
        let fence = record_scope.source_admission().fence().unwrap();
        for generation in [&nested, &replacement] {
            assert!(matches!(
                generation.runtime_lease().admit_source(),
                Err(GenerationAdmissionError::Closed { scope, .. }) if scope == record_scope.scope()
            ));
        }
        assert!(matches!(
            source.claim_child_prerequisite(None),
            Err(GenerationAdmissionError::Closed { scope, .. }) if scope == record_scope.scope()
        ));
        drop(root.runtime_lease().admit_source().unwrap());
        fence
            .reopen_with(record_scope.original_source(), |reopen| {
                reopen.commit();
                Ok::<_, ()>(())
            })
            .unwrap()
            .unwrap();
        drop(nested.runtime_lease().admit_source().unwrap());
        assert_eq!(history.session.retire_scope(placement).scopes_retired, 1);
        for generation in [nested, replacement] {
            assert!(matches!(
                SourceDependency::Generation(generation).claim_child_prerequisite(None),
                Err(GenerationAdmissionError::StaleSourceLease)
            ));
        }
        drop(root.runtime_lease().admit_source().unwrap());
    }

    struct PopulationBehavior {
        start_entered: Option<tokio::sync::oneshot::Sender<()>>,
        start_release: Option<tokio::sync::oneshot::Receiver<()>>,
        stopped_entered: Option<tokio::sync::oneshot::Sender<()>>,
        stopped_release: Option<tokio::sync::oneshot::Receiver<()>>,
        realm: crate::CleanupComponentOutcome,
    }

    impl crate::KernelBehavior for PopulationBehavior {
        fn start<'a>(
            &'a mut self,
            _context: &'a crate::KernelContext,
        ) -> futures_util::future::BoxFuture<
            'a,
            Result<crate::KernelStep<()>, crate::KernelBehaviorError>,
        > {
            let entered = self.start_entered.take().unwrap();
            let release = self.start_release.take().unwrap();
            Box::pin(async move {
                entered.send(()).unwrap();
                release.await.unwrap();
                Ok(crate::KernelStep::Stop {
                    output: (),
                    terminal: crate::ActorTerminal::new(
                        crate::ActorExitKind::Completed,
                        "population actor completed during startup",
                    ),
                })
            })
        }

        fn cast<'a>(
            &'a mut self,
            _context: &'a crate::KernelContext,
            _sender: crate::ActorRef,
            _request: crate::MailboxValue,
        ) -> futures_util::future::BoxFuture<
            'a,
            Result<crate::KernelStep<()>, crate::KernelBehaviorError>,
        > {
            unreachable!("population fixture runs only startup and cleanup")
        }

        fn call<'a>(
            &'a mut self,
            _context: &'a crate::KernelContext,
            _caller: crate::ActorRef,
            _ancestry: crate::CallAncestry,
            _request: crate::MailboxValue,
        ) -> futures_util::future::BoxFuture<
            'a,
            Result<crate::KernelStep<crate::MailboxValue>, crate::KernelBehaviorError>,
        > {
            unreachable!("population fixture runs only startup and cleanup")
        }

        fn tool<'a>(
            &'a mut self,
            _context: &'a crate::KernelContext,
            _invocation: exomonad_tool::ToolInvocation,
            _capture: Option<Arc<dyn crate::HostedCheckpointCapture>>,
        ) -> futures_util::future::BoxFuture<
            'a,
            Result<crate::KernelStep<serde_json::Value>, crate::KernelInvocationFailure>,
        > {
            unreachable!("population fixture runs only startup and cleanup")
        }

        fn dispatch_workbench(
            &mut self,
            _context: &crate::KernelContext,
            _invocation: crate::ActorWorkbenchInvocation,
            _control: Option<Arc<crate::WorkbenchExecutionControl>>,
        ) -> crate::WorkbenchDispatch<Self> {
            unreachable!("population fixture runs only startup and cleanup")
        }

        fn external_application_failed<'a>(
            &'a mut self,
            _context: &'a crate::KernelContext,
            _failure: crate::ExternalApplicationFailure,
        ) -> futures_util::future::BoxFuture<'a, crate::ExternalFailureDisposition> {
            unreachable!("population fixture has no external application")
        }

        fn shutdown<'a>(
            &'a mut self,
            _context: &'a crate::KernelContext,
            _terminal: &'a crate::ActorTerminal,
        ) -> futures_util::future::BoxFuture<'a, Result<(), crate::KernelBehaviorError>> {
            Box::pin(async { Ok(()) })
        }

        fn shutdown_components<'a>(
            &'a mut self,
            _context: &'a crate::KernelContext,
            _terminal: &'a crate::ActorTerminal,
            _deadline: tokio::time::Instant,
        ) -> futures_util::future::BoxFuture<
            'a,
            (
                crate::CleanupComponentOutcome,
                crate::CleanupComponentOutcome,
            ),
        > {
            let realm = self.realm.clone();
            // This native-only behavior allocates no runtime realm. Its
            // configured component result is retained by the real wrapper.
            Box::pin(async move { (crate::CleanupComponentOutcome::Confirmed, realm) })
        }

        fn stopped<'a>(
            &'a mut self,
            _context: &'a crate::KernelContext,
            _terminal: &'a crate::ActorTerminal,
        ) -> futures_util::future::BoxFuture<'a, ()> {
            let entered = self.stopped_entered.take().unwrap();
            let release = self.stopped_release.take().unwrap();
            Box::pin(async move {
                entered.send(()).unwrap();
                release.await.unwrap();
            })
        }

        fn child_exited(&mut self, _notice: crate::ChildExitNotice) {
            unreachable!("population fixture owns no children")
        }
    }

    async fn assert_actual_publication_body_refusal(
        preparation: super::super::ActorGenerationRetirementPreparation,
        state: &Arc<super::super::InstalledToolsState>,
        expected: &Arc<super::super::ActorGeneration>,
        target: GenerationDependency,
        decision: &Arc<tidepool_runtime::session::PublicationDecision>,
    ) {
        use super::super::{
            ActorGenerationCommit, ActorGenerationRetirementCutoff,
            ActorGenerationRetirementPreparationOutcome, InstalledToolsAvailability,
        };
        let compiler_calls = tidepool_extract_cmd::extract_spawn_count();
        let (prepared, driver) = preparation.into_parts();
        let (mut reserved, publisher) = match driver
            .reserve(prepared)
            .unwrap_or_else(|_| panic!("the issued driver must accept its same preparation"))
        {
            ActorGenerationRetirementPreparationOutcome::Reserved {
                reserved,
                publisher,
            } => (reserved, publisher),
            ActorGenerationRetirementPreparationOutcome::Refused(reason) => panic!("{reason}"),
            ActorGenerationRetirementPreparationOutcome::Failed(error) => panic!("{error}"),
        };
        let observer = reserved.attempt_observer();
        let mut original = match reserved.fence_original() {
            ActorGenerationRetirementCutoff::Fenced(fence) => fence,
            _ => panic!("the actual live owner must fence its exact selected A"),
        };
        assert!(matches!(&state.0.lock().availability,
            InstalledToolsAvailability::PublicationInProgress(attempt)
                if Arc::ptr_eq(attempt, &observer.0)));
        assert!(SourceDependency::Generation(expected.dependency().clone())
            .claim()
            .is_err());
        assert!(SourceDependency::Generation(target.clone())
            .claim()
            .is_err());
        assert_eq!(
            decision.request_cancellation(),
            tidepool_runtime::session::PublicationCancellation::RequestedBeforeCommit
        );
        let mut refusal = reserved.into_publication_owner();
        let body = refusal.take_body().unwrap();
        let result = publisher
            .run(body)
            .await
            .unwrap_or_else(|_| panic!("the issued publisher must accept its same body"));
        refusal
            .record_body(result)
            .unwrap_or_else(|_| panic!("the retained owner must accept its exact body result"));
        let primary = refusal.failure_outcome().unwrap().clone();
        assert!(matches!(
            primary.as_ref(),
            Ok(ActorGenerationCommit::Refused(_))
        ));
        assert!(
            !refusal.settled_obligations(),
            "a pre-effect body still retains its armed source owner"
        );
        assert!(Arc::ptr_eq(refusal.failure_outcome().unwrap(), &primary));
        assert!(matches!(&state.0.lock().availability,
            InstalledToolsAvailability::PublicationInProgress(attempt)
                if Arc::ptr_eq(attempt, &observer.0)));
        assert!(state.current_generation().is_none());
        assert!(SourceDependency::Generation(expected.dependency().clone())
            .claim()
            .is_err());
        assert!(SourceDependency::Generation(target.clone())
            .claim()
            .is_err());
        assert!(matches!(
            refusal.refuse_retirement(&mut original),
            super::super::PublicationOwnerSettlement::Restored
        ));
        assert!(Arc::ptr_eq(refusal.failure_outcome().unwrap(), &primary));
        assert!(Arc::ptr_eq(&state.current_generation().unwrap(), expected));
        drop(
            SourceDependency::Generation(expected.dependency().clone())
                .claim()
                .unwrap(),
        );
        drop(SourceDependency::Generation(target).claim().unwrap());
        assert_eq!(
            decision.phase(),
            tidepool_runtime::session::PublicationPhase::CancellationRequested
        );
        assert_eq!(
            tidepool_extract_cmd::extract_spawn_count(),
            compiler_calls,
            "observed cancellation and source settlement never replay the compiler"
        );
        assert!(
            refusal.settled_obligations(),
            "the actual cancelled Ephemeral body issued diagnostic-only settlement"
        );
        assert!(matches!(
            refusal.diagnostic_outcome(),
            Some((
                _,
                super::super::ActorGenerationPublicationRefusalObservation::Refused
            ))
        ));
    }

    pub(crate) async fn assert_native_retirement_owner_control(
        workbench: &super::super::ResidentActorWorkbench<frunk::HNil, tidepool_mcp::CapturedOutput>,
        state: Arc<super::super::InstalledToolsState>,
        context: crate::ActorSessionContext,
        descriptor: crate::ActorDescriptor,
        expected: Arc<super::super::ActorGeneration>,
        prepared: super::super::PreparedActorGeneration,
        control: crate::local_actor::run_control::GenerationRetirementNativeControl,
    ) {
        assert_eq!(expected.context().actor, context.actor);
        assert!(Arc::ptr_eq(&state.current_generation().unwrap(), &expected));
        let external = expected.dependency().prerequisite().as_ref().unwrap();
        assert_eq!(
            external.published_generation().actor(),
            crate::ActorRef::first(crate::ActorId(99))
        );
        let inherited = prepared
            .candidate
            .installation
            .source_dependency()
            .generation()
            .unwrap()
            .prerequisite()
            .as_ref()
            .unwrap();
        assert!(inherited
            .published_generation()
            .same_owner(external.published_generation()));
        assert!(Arc::ptr_eq(&inherited.scope, &external.scope));
        let (directory, directory_task) = crate::LocalActorDirectory::start().await.unwrap();
        let (start_entered, starting) = tokio::sync::oneshot::channel();
        let (start_release, continue_start) = tokio::sync::oneshot::channel();
        let (stopped_entered, stopped) = tokio::sync::oneshot::channel();
        let (stopped_release, continue_stop) = tokio::sync::oneshot::channel();
        let identity = context.actor;
        let spawning = tokio::spawn(
            crate::local_actor::spawn_local_actor_in_directory_with_identity(
                None,
                PopulationBehavior {
                    start_entered: Some(start_entered),
                    start_release: Some(continue_start),
                    stopped_entered: Some(stopped_entered),
                    stopped_release: Some(continue_stop),
                    realm: crate::CleanupComponentOutcome::Confirmed,
                },
                identity,
                directory.clone(),
            ),
        );
        tokio::time::timeout(std::time::Duration::from_secs(10), starting)
            .await
            .unwrap()
            .unwrap();
        let actor = directory.resolve(identity).await.unwrap().unwrap();
        assert_eq!(actor.identity(), expected.context().actor);
        let kernel = directory.context(identity).await.unwrap().unwrap();
        let runner = workbench.boundary_runner();
        kernel
            .lifecycle()
            .configure_resident(
                context.clone(),
                descriptor.clone(),
                None,
                Arc::new(runner.clone()),
                None,
                None,
            )
            .await
            .unwrap();
        kernel
            .register_resident(context, descriptor, false)
            .await
            .unwrap();
        assert_eq!(
            kernel.lifecycle().generation_published(expected.clone()),
            crate::kernel::GenerationPublicationNotification::Accepted
        );
        let observed = kernel
            .lifecycle()
            .public_owner(Some(expected.public_owner().clone()), false)
            .await
            .unwrap();
        assert!(Arc::ptr_eq(&observed, expected.public_owner()));
        assert_eq!(kernel.lifecycle().identity(), identity);
        let publication = tidepool_runtime::session::PublicationDecision::new();
        let mut publisher = workbench.generation_publisher(
            state.clone(),
            super::super::ActorPublicationOwner::Actor(kernel.lifecycle().clone()),
        );
        let disposed = (control
            == crate::local_actor::run_control::GenerationRetirementNativeControl::KillAfterReserveDisposalPanic)
            .then(|| Arc::new(std::sync::atomic::AtomicBool::new(false)));
        if let Some(disposed) = &disposed {
            publisher = publisher.with_disposal_probe(disposed.clone());
        }
        let target = prepared
            .candidate
            .installation
            .source_dependency()
            .generation()
            .unwrap()
            .clone();
        let target_fence = (control
            == crate::local_actor::run_control::GenerationRetirementNativeControl::ReservationTargetClosed)
            .then(|| target.fence().unwrap());
        let preparation = publisher.into_publication_preparation(
            prepared,
            publication.clone(),
            super::super::ActorGenerationPublication::Terminal,
        );
        assert_eq!(preparation.actor(), actor.identity());
        assert!(Arc::ptr_eq(
            preparation.expected_generation().unwrap(),
            &expected
        ));
        assert!(actor.terminal().get().is_none());
        if control
            == crate::local_actor::run_control::GenerationRetirementNativeControl::PublicationBodyRefusal
        {
            assert_actual_publication_body_refusal(
                preparation, &state, &expected, target, &publication,
            )
            .await;
            directory
                .assert_retirement_owner_loss_without_attempt(directory_task)
                .await;
        } else if control == crate::local_actor::run_control::GenerationRetirementNativeControl::WorkerCapturedSourceRefusalDeliveryLost {
            directory.assert_captured_source_refusal_delivery_lost(
                directory_task, preparation, state, expected, publication, target,
                kernel.lifecycle().clone(),
            ).await;
        } else if let Some(target_fence) = target_fence {
            directory
                .assert_generation_retirement_reservation_failed(
                    directory_task,
                    preparation,
                    state,
                    expected,
                    publication,
                    target_fence,
                )
                .await;
        } else {
            directory
                .assert_generation_retirement_owner_control(
                    directory_task,
                    preparation,
                    state,
                    expected,
                    publication,
                    target,
                    control,
                    disposed,
                )
                .await;
        }
        assert!(actor.terminal().get().is_none());
        assert!(
            actor.terminal().requested_shutdown().is_none(),
            "native control loss must not initiate an actor stop"
        );
        start_release.send(()).unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(10), stopped)
            .await
            .unwrap()
            .unwrap();
        stopped_release.send(()).unwrap();
        let result = tokio::time::timeout(std::time::Duration::from_secs(10), spawning)
            .await
            .unwrap()
            .unwrap();
        let error = match result {
            Err(error @ ractor::SpawnErr::StartupFailed(_)) => error,
            _ => panic!("startup cannot attach its lifecycle after the real run owner is lost"),
        };
        let ractor::SpawnErr::StartupFailed(ref failure) = error else {
            unreachable!()
        };
        assert!(matches!(
            failure.source().and_then(|cause| cause.downcast_ref::<crate::local_actor::StartupFailureCause>()),
            Some(crate::local_actor::StartupFailureCause::Lifecycle(crate::KernelCallFailure::TargetUnavailable(actor))) if *actor == identity
        ));
        let cleanup = crate::local_actor::startup_cleanup(&error)
            .expect("the real refused startup retains its cleanup observation");
        assert_eq!(cleanup.actor, identity);
        assert_eq!(cleanup.hook, crate::CleanupComponentOutcome::Confirmed);
        assert_eq!(cleanup.realm, crate::CleanupComponentOutcome::Confirmed);
        assert!(matches!(
            cleanup.children,
            crate::CleanupComponentOutcome::Unconfirmed(_)
        ));
        actor
            .address()
            .get_cell()
            .wait(Some(std::time::Duration::from_secs(10)))
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn generation_population_reports_actual_unclassified_child_without_stopping_it() {
        use crate::local_actor::run_control::{
            GenerationCollateralIdentity, GenerationLifetimeEdge,
        };
        struct PhysicalChild;
        impl ractor::Actor for PhysicalChild {
            type Msg = ();
            type State = ();
            type Arguments = ();
            async fn pre_start(
                &self,
                _myself: ractor::ActorRef<()>,
                (): (),
            ) -> Result<(), ractor::ActorProcessingErr> {
                Ok(())
            }
        }

        let mut history = History::new();
        let dependency = generation(&mut history, NotebookGenerationId::INITIAL, None);
        let (directory, directory_task) = crate::LocalActorDirectory::start().await.unwrap();
        let reservation = directory
            .reserve_source_actor(
                &SourceDependency::Generation(dependency.clone()),
                crate::Incarnation::FIRST,
            )
            .await
            .unwrap();
        let identity = reservation.identity();
        let terminal = reservation.terminal().clone();
        let (start_entered, starting) = tokio::sync::oneshot::channel();
        let (start_release, continue_start) = tokio::sync::oneshot::channel();
        let (stopped_entered, stopped) = tokio::sync::oneshot::channel();
        let (stopped_release, continue_stop) = tokio::sync::oneshot::channel();
        let spawning = tokio::spawn(crate::local_actor::spawn_reserved_local_actor(
            None,
            PopulationBehavior {
                start_entered: Some(start_entered),
                start_release: Some(continue_start),
                stopped_entered: Some(stopped_entered),
                stopped_release: Some(continue_stop),
                realm: crate::CleanupComponentOutcome::Confirmed,
            },
            reservation,
            directory.clone(),
        ));
        tokio::time::timeout(std::time::Duration::from_secs(10), starting)
            .await
            .unwrap()
            .unwrap();
        let parent = directory.resolve(identity).await.unwrap().unwrap();
        let (child, child_task) = <PhysicalChild as ractor::Actor>::spawn_linked(
            None,
            PhysicalChild,
            (),
            parent.address().get_cell(),
        )
        .await
        .unwrap();
        let fence = dependency.fence().unwrap();
        let population = directory.generation_population(&fence).await.unwrap();
        assert_eq!(population.resources.len(), 1);
        assert_eq!(population.collateral.len(), 1);
        assert_eq!(
            population.collateral[0].affected,
            GenerationCollateralIdentity::UnclassifiedPhysical(child.get_id())
        );
        assert_eq!(
            population.collateral[0].edge,
            GenerationLifetimeEdge::PhysicalSupervision
        );
        assert!(terminal.get().is_none());
        assert!(terminal.requested_shutdown().is_none());
        assert_ne!(child.get_status(), ractor::ActorStatus::Stopped);
        fence.reopen().unwrap();
        drop(SourceDependency::Generation(dependency).claim().unwrap());

        child
            .stop_and_wait(None, Some(std::time::Duration::from_secs(2)))
            .await
            .unwrap();
        child_task.await.unwrap();
        start_release.send(()).unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(10), stopped)
            .await
            .unwrap()
            .unwrap();
        stopped_release.send(()).unwrap();
        let (_, task) = spawning.await.unwrap().unwrap();
        task.await.unwrap();
        directory.stop_owner_for_test().await;
        directory_task.await.unwrap();
    }

    #[tokio::test]
    async fn generation_population_preserves_abandoned_source_reservation_uncertainty() {
        use crate::local_actor::run_control::{
            GenerationResourceIdentity as Identity, GenerationResourceState as State,
        };
        let mut history = History::new();
        let dependency = generation(&mut history, NotebookGenerationId::INITIAL, None);
        let (directory, task) = crate::LocalActorDirectory::start().await.unwrap();
        let reservation = directory
            .reserve_source_actor(
                &SourceDependency::Generation(dependency.clone()),
                crate::Incarnation::FIRST,
            )
            .await
            .unwrap();
        let actor = reservation.identity();
        let terminal = reservation.terminal().clone();
        let fence = dependency.fence().unwrap();
        let ready = directory.generation_population(&fence).await.unwrap();
        assert!(ready.dependency.same_owner(&dependency));
        assert_eq!(ready.resources.len(), 1);
        assert_eq!(ready.resources[0].identity, Identity::Actor(actor));
        assert_eq!(ready.resources[0].state, State::Starting);

        drop(reservation);
        // Drop enqueues AbandonReservation before this observation on the
        // same directory owner; no polling or direct phase writes are needed.
        let abandoned = directory.generation_population(&fence).await.unwrap();
        assert_eq!(abandoned.resources.len(), 1);
        assert_eq!(abandoned.resources[0].identity, Identity::Actor(actor));
        assert!(matches!(
            abandoned.resources[0].state,
            State::CleanupUnconfirmed(_)
        ));
        assert!(terminal.requested_shutdown().is_some());
        assert!(terminal.get().is_none());
        assert!(terminal.cleanup().is_none());
        directory.stop_owner_for_test().await;
        task.await.unwrap();
    }

    #[tokio::test]
    async fn generation_population_observes_terminal_cleanup_before_executor_ack() {
        use crate::local_actor::run_control::{
            GenerationResourceIdentity as Identity, GenerationResourceState as State,
        };
        for realm in [
            crate::CleanupComponentOutcome::Unsupported,
            crate::CleanupComponentOutcome::Unconfirmed("native cleanup not confirmed".into()),
            crate::CleanupComponentOutcome::Confirmed,
        ] {
            let mut history = History::new();
            let dependency = generation(&mut history, NotebookGenerationId::INITIAL, None);
            let (directory, directory_task) = crate::LocalActorDirectory::start().await.unwrap();
            let reservation = directory
                .reserve_source_actor(
                    &SourceDependency::Generation(dependency.clone()),
                    crate::Incarnation::FIRST,
                )
                .await
                .unwrap();
            let identity = reservation.identity();
            let terminal = reservation.terminal().clone();
            let (start_entered, starting) = tokio::sync::oneshot::channel();
            let (start_release, continue_start) = tokio::sync::oneshot::channel();
            let (stopped_entered, stopped) = tokio::sync::oneshot::channel();
            let (stopped_release, continue_stop) = tokio::sync::oneshot::channel();
            let spawning = tokio::spawn(crate::local_actor::spawn_reserved_local_actor(
                None,
                PopulationBehavior {
                    start_entered: Some(start_entered),
                    start_release: Some(continue_start),
                    stopped_entered: Some(stopped_entered),
                    stopped_release: Some(continue_stop),
                    realm: realm.clone(),
                },
                reservation,
                directory.clone(),
            ));
            tokio::time::timeout(std::time::Duration::from_secs(10), starting)
                .await
                .expect("real registered actor reaches start")
                .unwrap();
            assert!(!spawning.is_finished());
            assert!(terminal.get().is_none());
            let fence = dependency.fence().unwrap();
            let live = directory.generation_population(&fence).await.unwrap();
            assert!(live.dependency.same_owner(&dependency));
            assert_eq!(live.resources.len(), 1);
            assert_eq!(live.resources[0].identity, Identity::Actor(identity));
            assert_eq!(live.resources[0].state, State::Starting);

            start_release.send(()).unwrap();
            tokio::time::timeout(std::time::Duration::from_secs(10), stopped)
                .await
                .expect("real cleanup and terminal publication reach stopped")
                .unwrap();
            assert!(!spawning.is_finished(), "executor ack has not been sent");
            assert_eq!(
                terminal.get().unwrap().kind,
                crate::ActorExitKind::Completed
            );
            let cleanup = terminal.cleanup().expect("actual retained cleanup");
            assert_eq!(cleanup.realm, realm);
            assert_eq!(cleanup.hook, crate::CleanupComponentOutcome::Confirmed);
            assert_eq!(cleanup.children, crate::CleanupComponentOutcome::Confirmed);
            assert_eq!(
                cleanup.is_confirmed(),
                matches!(realm, crate::CleanupComponentOutcome::Confirmed)
            );
            let population = directory.generation_population(&fence).await.unwrap();
            if matches!(realm, crate::CleanupComponentOutcome::Confirmed) {
                assert!(population.resources.is_empty());
            } else {
                assert_eq!(population.resources.len(), 1);
                assert_eq!(population.resources[0].identity, Identity::Actor(identity));
                assert!(matches!(
                    population.resources[0].state,
                    State::CleanupUnconfirmed(_)
                ));
            }

            stopped_release.send(()).unwrap();
            let (actor, task) = spawning
                .await
                .unwrap()
                .expect("successful completed startup");
            assert_eq!(actor.identity(), identity);
            task.await.unwrap();
            let acknowledged = directory.generation_population(&fence).await.unwrap();
            assert_eq!(acknowledged.resources, population.resources);
            assert_eq!(terminal.cleanup(), Some(cleanup));
            // Unknown remains an observed retained result; stopping this test's
            // empty native owner is not a successful finish_run certificate.
            directory.stop_owner_for_test().await;
            directory_task.await.unwrap();
        }
    }
}

#[cfg(test)]
pub(crate) use tests::assert_native_retirement_owner_control;
