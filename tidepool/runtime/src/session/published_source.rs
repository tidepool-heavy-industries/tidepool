//! Publication of compiler-issued frozen source originals at one actor scope.

use std::sync::Arc;

use tidepool_codegen::scope::ScopeId;
use tidepool_toolchain::artifacts::PublishedSourceOriginalSelection;
use tidepool_toolchain::declaration_join::ExactDeclarationContext;

use super::admission::RuntimeAdmissionOwner;
use super::{PersistentSession, PublicVisibilitySnapshot, SessionError, SessionTransitionReason};

/// A compiler-issued source publication and the closed installation that can
/// supply its historical native sites. Reopened compiler facts alone carry
/// no live source issuer.
#[derive(Clone, Debug)]
pub struct RuntimePublishedSource {
    pub(super) selection: Arc<PublishedSourceOriginalSelection>,
    pub(super) origin: Option<Arc<super::RuntimeOriginalSource>>,
}

/// A public Original paired by its closed native installation with the runtime
/// source that installed it. Forwarding a publication does not issue a reinstall.
#[derive(Clone, Debug)]
pub struct InstalledSourcePublication {
    pub(super) selection: Arc<PublishedSourceOriginalSelection>,
    pub(super) origin: Arc<super::RuntimeOriginalSource>,
}

impl InstalledSourcePublication {
    pub fn selection(&self) -> &Arc<PublishedSourceOriginalSelection> {
        &self.selection
    }

    pub fn publication(&self) -> RuntimePublishedSource {
        RuntimePublishedSource {
            selection: self.selection.clone(),
            origin: Some(self.origin.clone()),
        }
    }
}

impl From<Arc<PublishedSourceOriginalSelection>> for RuntimePublishedSource {
    fn from(selection: Arc<PublishedSourceOriginalSelection>) -> Self {
        Self {
            selection,
            origin: None,
        }
    }
}

impl RuntimePublishedSource {
    pub fn selection(&self) -> &Arc<PublishedSourceOriginalSelection> {
        &self.selection
    }

    pub(super) fn same_custody(&self, other: &Self) -> bool {
        self.selection
            .same_authenticated_selection(&other.selection)
            && match (&self.origin, &other.origin) {
                (Some(left), Some(right)) => Arc::ptr_eq(left, right),
                (None, None) => true,
                _ => false,
            }
    }
}

/// A source proposal bound to the exact current visibility. Dropping it changes
/// neither the public compiler view nor its epoch.
pub struct PendingPublishedSourceOriginals {
    owner: Arc<RuntimeAdmissionOwner>,
    owner_epoch: u64,
    admitted: PublicVisibilitySnapshot,
    view_digest: [u8; 32],
    context: Arc<ExactDeclarationContext>,
    selections: Vec<RuntimePublishedSource>,
}

static_assertions::assert_not_impl_any!(PendingPublishedSourceOriginals: Clone, Copy);

impl PersistentSession {
    /// Compose against the current publication baseline. Only authenticated
    /// original selections enter this namespace; conflicting owners refuse.
    pub fn stage_published_source_originals_in(
        &mut self,
        scope: ScopeId,
        selection: Arc<PublishedSourceOriginalSelection>,
    ) -> Result<PendingPublishedSourceOriginals, SessionError> {
        self.stage_published_source_original_selections_in(scope, vec![selection.into()])
    }

    pub fn stage_published_source_original_selections_in(
        &mut self,
        scope: ScopeId,
        selections: Vec<RuntimePublishedSource>,
    ) -> Result<PendingPublishedSourceOriginals, SessionError> {
        let admitted = self
            .public_visibility_snapshot_in(scope)
            .ok_or(SessionTransitionReason::ScopeRevoked)?;
        let view_digest = self
            .compile_view_digest_in(scope)
            .ok_or(SessionTransitionReason::ScopeRevoked)?;
        let base = self.lib().current_exact_context_in(scope);
        let mut context = match base {
            Some(base) => (*base).clone(),
            None => ExactDeclarationContext::empty(),
        };
        for selection in &selections {
            context = context.with_published_source_originals(&selection.selection)?;
        }
        Ok(PendingPublishedSourceOriginals {
            owner: self.admission_owner().clone(),
            owner_epoch: self.admission_owner().epoch(),
            admitted,
            view_digest,
            context: Arc::new(context),
            selections,
        })
    }
}

/// One source proposal and its exact prospective World request. Keeping them
/// together prevents another same-epoch proposal from supplying the answer.
pub struct AdmittedPublishedSourceWorld {
    pending: PendingPublishedSourceOriginals,
    admitted: super::AdmittedInspectionWorld,
    settlement: SourcePublicationSettlement,
}

impl AdmittedPublishedSourceWorld {
    pub fn residency(&self) -> &super::ResidentSessionResidency {
        self.admitted.residency()
    }
}

pub struct PreparedPublishedSourceWorld {
    pending: PendingPublishedSourceOriginals,
    world: super::inspection::PreparedCompilerWorld,
    settlement: SourcePublicationSettlement,
}

/// The same proposal after its actual compiler transaction has settled.
pub struct CompletedPublishedSourceWorld {
    pending: PendingPublishedSourceOriginals,
    world: Arc<super::CompletedCompilerWorld>,
    settlement: SourcePublicationSettlement,
}

impl CompletedPublishedSourceWorld {
    pub fn compiler_world(&self) -> &Arc<super::CompletedCompilerWorld> {
        &self.world
    }
}

enum SourcePublicationSettlement {
    Ordinary {
        owner: Option<super::RecoveryPublicOwner>,
    },
    Bootstrap {
        bootstrap: Option<super::DurablePublicBootstrap>,
    },
}

static_assertions::assert_not_impl_any!(AdmittedPublishedSourceWorld: Clone, Copy);
static_assertions::assert_not_impl_any!(PreparedPublishedSourceWorld: Clone, Copy);
static_assertions::assert_not_impl_any!(CompletedPublishedSourceWorld: Clone, Copy);

pub fn run_admitted_published_source_world(
    owner: &super::RuntimeSourceCompilerTransaction,
    admitted: AdmittedPublishedSourceWorld,
    capture_sources: impl FnOnce() -> Result<
        Option<Arc<tidepool_toolchain::compiler_world::CapturedCompilerSources>>,
        super::WorldInspectionError,
    >,
) -> Result<PreparedPublishedSourceWorld, super::WorldInspectionError> {
    let world = super::run_admitted_compiler_world(owner, admitted.admitted, capture_sources)?;
    Ok(PreparedPublishedSourceWorld {
        pending: admitted.pending,
        world,
        settlement: admitted.settlement,
    })
}

pub fn finish_admitted_published_source_world(
    settled: crate::CompilerTransactionSettled<
        Result<PreparedPublishedSourceWorld, super::WorldInspectionError>,
    >,
) -> Result<CompletedPublishedSourceWorld, super::WorldInspectionError> {
    let (prepared, cancellation) =
        super::inspection::finish_world_operation(settled, |prepared| &prepared.world.origin)?;
    Ok(CompletedPublishedSourceWorld {
        pending: prepared.pending,
        settlement: prepared.settlement,
        world: Arc::new(super::CompletedCompilerWorld {
            association: prepared.world.association,
            custody: prepared.world.custody,
            cancellation,
        }),
    })
}

impl PersistentSession {
    fn validate_source_proposal(
        &self,
        pending: &PendingPublishedSourceOriginals,
    ) -> Result<(), SessionError> {
        if !Arc::ptr_eq(&pending.owner, self.admission_owner())
            || pending.owner_epoch != self.admission_owner().epoch()
        {
            return Err(SessionTransitionReason::OwnerChanged.into());
        }
        let scope = pending.admitted.scope;
        if self.public_visibility_snapshot_in(scope).as_ref() != Some(&pending.admitted)
            || self.compile_view_digest_in(scope).as_ref() != Some(&pending.view_digest)
        {
            return Err(SessionTransitionReason::PublicBaselineChanged.into());
        }
        Ok(())
    }

    pub(super) fn capture_published_source_world(
        &mut self,
        pending: PendingPublishedSourceOriginals,
        source: &super::GenerationArtifactReference,
        original_source: &Arc<super::RuntimeOriginalSource>,
        residency: super::ResidentSessionResidency,
        hidden: impl Fn(tidepool_repr::SessionVarId) -> bool,
    ) -> Result<AdmittedPublishedSourceWorld, SessionError> {
        let scope = pending.admitted.scope;
        let owner = self.source_publication_owner(scope)?;
        if let Some(owner) = &owner {
            self.validate_durable_public_admission(owner, scope)?;
        }
        self.capture_source_world_proposal(
            pending,
            SourcePublicationSettlement::Ordinary { owner },
            source,
            original_source,
            residency,
            hidden,
        )
    }

    fn source_publication_owner(
        &self,
        scope: ScopeId,
    ) -> Result<Option<super::RecoveryPublicOwner>, SessionError> {
        let mut owners = self
            .lib()
            .durable_public_scopes
            .iter()
            .filter(|(_, candidate)| **candidate == scope)
            .map(|(owner, _)| owner.clone());
        let owner = owners.next();
        if owners.next().is_some() {
            return Err(SessionError::WrongPublicManifestTicket);
        }
        Ok(owner)
    }

    pub(super) fn capture_published_source_bootstrap_world(
        &mut self,
        scope: ScopeId,
        selections: Vec<RuntimePublishedSource>,
        bootstrap: Option<super::DurablePublicBootstrap>,
        source: &super::GenerationArtifactReference,
        original_source: &Arc<super::RuntimeOriginalSource>,
        residency: super::ResidentSessionResidency,
        hidden: impl Fn(tidepool_repr::SessionVarId) -> bool,
    ) -> Result<AdmittedPublishedSourceWorld, SessionError> {
        match &bootstrap {
            Some(bootstrap)
                if self.validate_durable_public_bootstrap(bootstrap)?.scope == scope => {}
            None if self.source_publication_owner(scope)?.is_none() => {}
            _ => return Err(SessionError::WrongPublicManifestTicket),
        }
        let pending = self.stage_published_source_original_selections_in(scope, selections)?;
        self.capture_source_world_proposal(
            pending,
            SourcePublicationSettlement::Bootstrap { bootstrap },
            source,
            original_source,
            residency,
            hidden,
        )
    }

    fn capture_source_world_proposal(
        &mut self,
        pending: PendingPublishedSourceOriginals,
        settlement: SourcePublicationSettlement,
        source: &super::GenerationArtifactReference,
        original_source: &Arc<super::RuntimeOriginalSource>,
        residency: super::ResidentSessionResidency,
        hidden: impl Fn(tidepool_repr::SessionVarId) -> bool,
    ) -> Result<AdmittedPublishedSourceWorld, SessionError> {
        self.validate_source_proposal(&pending)?;
        let scope = pending.admitted.scope;
        let epoch = self.prepare_public_visibility_advance(scope)?;
        let key = self
            .compile_view_key_in(scope)
            .ok_or(SessionError::StaleStagedDeclaration)?
            .with_public_epoch(epoch);
        let admitted = self.capture_compiler_world_with_context(
            scope,
            source,
            original_source,
            residency,
            hidden,
            key,
            Some(pending.context.clone()),
        )?;
        Ok(AdmittedPublishedSourceWorld {
            pending,
            admitted,
            settlement,
        })
    }
}

impl PersistentSession {
    /// Ordinary extension uses the caller's existing cancellation/publication decision.
    pub fn commit_published_source_world(
        &mut self,
        completed: CompletedPublishedSourceWorld,
        publication: &Arc<super::PublicationDecision>,
    ) -> Result<super::PublicManifestCommit, SessionError> {
        if !matches!(
            completed.settlement,
            SourcePublicationSettlement::Ordinary { .. }
        ) {
            return Err(SessionTransitionReason::WrongPhase.into());
        }
        self.commit_source_world_admitted(completed, Some(publication))
    }

    /// Native bootstrap retains its own affine authority; it does not fabricate
    /// a notebook execution's publication decision.
    pub fn publish_source_bootstrap_world(
        &mut self,
        completed: CompletedPublishedSourceWorld,
    ) -> Result<super::PublicManifestCommit, SessionError> {
        if !matches!(
            completed.settlement,
            SourcePublicationSettlement::Bootstrap { .. }
        ) {
            return Err(SessionTransitionReason::WrongPhase.into());
        }
        self.commit_source_world_admitted(completed, None)
    }

    fn commit_source_world_admitted(
        &mut self,
        completed: CompletedPublishedSourceWorld,
        publication: Option<&Arc<super::PublicationDecision>>,
    ) -> Result<super::PublicManifestCommit, SessionError> {
        let original = completed.world.custody.original_source.clone();
        let target = completed.world.custody.target.clone();
        let world = completed.world.world().clone();
        target.with_compiler_world_admission(
            &world,
            super::admission::CompilerWorldAdmission::Install,
            |_| {
                super::RuntimeOriginalSource::with_sources_and_targets(
                    [original],
                    [target.clone()],
                    |sources, _| {
                        super::RuntimeSourceAdmission::with_open_admissions(
                            sources.iter().map(|source| source.source_admission()),
                            || self.commit_source_world_open(completed, publication),
                        )
                    },
                )?
            },
        )?
    }

    fn commit_source_world_open(
        &mut self,
        completed: CompletedPublishedSourceWorld,
        publication: Option<&Arc<super::PublicationDecision>>,
    ) -> Result<super::PublicManifestCommit, SessionError> {
        let CompletedPublishedSourceWorld {
            pending,
            world,
            settlement,
        } = completed;
        self.validate_source_proposal(&pending)?;
        let scope = pending.admitted.scope;
        let owner = match settlement {
            SourcePublicationSettlement::Ordinary { owner } => {
                if self.source_publication_owner(scope)? != owner {
                    return Err(SessionError::WrongPublicManifestTicket);
                }
                if let Some(owner) = &owner {
                    self.validate_durable_public_admission(owner, scope)?;
                }
                owner
            }
            SourcePublicationSettlement::Bootstrap {
                bootstrap: Some(bootstrap),
            } => {
                if self.validate_durable_public_bootstrap(&bootstrap)?.scope != scope {
                    return Err(SessionError::WrongPublicManifestTicket);
                }
                Some(bootstrap.owner().clone())
            }
            SourcePublicationSettlement::Bootstrap { bootstrap: None } => {
                if self.source_publication_owner(scope)?.is_some() {
                    return Err(SessionError::WrongPublicManifestTicket);
                }
                None
            }
        };
        let epoch = self.prepare_public_visibility_advance(scope)?;
        let expected_key = self
            .compile_view_key_in(scope)
            .ok_or(SessionError::StaleStagedDeclaration)?
            .with_public_epoch(epoch);
        let base = &world.association.base;
        if base.scope != scope
            || base.key != expected_key
            || !base.original_source.matches(&world.custody.original_source)
            || !base.target.matches(&world.custody.target)
            || base.epoch != self.admission_owner().epoch()
            || !Arc::ptr_eq(&base.owner, self.admission_owner())
        {
            return Err(SessionError::StaleStagedDeclaration);
        }
        let context = super::recovery::ScopedCompilerContext::new(pending.context.clone());
        let staged = if let Some(owner) = &owner {
            let lib = self.lib();
            let state = lib
                .durable_graph
                .as_ref()
                .ok_or(SessionError::WrongPublicManifestTicket)?;
            let surface = state
                .graph
                .surface(owner)
                .map_err(|error| super::recovery::graph_error(&state.path, error))?
                .ok_or(SessionError::WrongPublicManifestTicket)?;
            let (graph, prepared_context) =
                super::recovery_hydration::stage_public_compiler_context(
                    &state.graph,
                    &state.artifact_root,
                    Some(&context),
                    surface.context_root.as_ref(),
                )?;
            let mut replacement = (*surface).clone();
            replacement.context_root = prepared_context
                .as_ref()
                .map(|context| context.root().clone());
            replacement.epoch = epoch;
            replacement.initial_facades = lib
                .initial_facades_in(scope)
                .map(|selected| selected.references().to_vec());
            replacement.set_visibility(
                pending.admitted.bindings.iter().map(|(name, id)| {
                    super::recovery::RecoveryPublicBinding {
                        name: name.clone(),
                        owner: super::recovery::RecoveryBindingId {
                            session: lib.id.0,
                            variable: id.raw(),
                        },
                    }
                }),
                self.recovery_source_instances(pending.admitted.source_instances.iter().cloned())?,
            );
            let mut candidate = graph.candidate();
            candidate
                .replace_surface(replacement)
                .map_err(|error| super::recovery::graph_error(&state.path, error))?;
            Some(
                candidate
                    .prepare(state.store_revision, state.allocation_ceiling)
                    .and_then(|staged| staged.with_compiler_context(prepared_context))
                    .map_err(|error| super::recovery::graph_error(&state.path, error))?,
            )
        } else {
            None
        };
        // All allocation for the new native selection precedes visibility.
        let mut tip = self.lib().tips.get(&scope).cloned().unwrap_or_default();
        tip.tip = pending.admitted.declaration_tip;
        tip.exact_context = Some(context);
        tip.inspection_world = Some(world.association.clone());
        for source in pending.selections {
            tip.native_sources.retain_publication(&source);
            let selection = source.selection;
            if !tip
                .published_sources
                .iter()
                .any(|old| Arc::ptr_eq(old, &selection))
            {
                tip.published_sources.push(selection);
            }
        }
        let path = self.lib().root.clone();
        self.lib_mut()
            .tips
            .try_reserve(1)
            .map_err(|error| SessionError::RecoveryManifest {
                path,
                detail: error.to_string(),
            })?;
        world
            .cancellation
            .checkpoint()
            .map_err(tidepool_toolchain::CompileError::from)?;
        let claim = match publication {
            Some(publication) => match publication.claim_commit() {
                Some(claim) => Some(claim),
                None => return Ok(super::PublicManifestCommit::Cancelled),
            },
            None => None,
        };
        let native_transition = match (|| -> Result<_, SessionError> {
            Ok(if staged.is_none() {
                self.lib()
                    .held_recovery_store()?
                    .as_ref()
                    .map(|store| store.begin_native_transition())
                    .transpose()
                    .map_err(|error| SessionError::RecoveryStore(Box::new(error)))?
            } else {
                None
            })
        })() {
            Ok(transition) => transition,
            Err(error) => {
                if let Some(claim) = claim {
                    claim.before_rename_failure();
                }
                return Err(error);
            }
        };
        let receipt = match staged {
            Some(staged) => match staged.commit() {
                super::StoreDisposition::Committed((graph, receipt)) => {
                    self.lib_mut()
                        .install_committed_recovery_graph(graph, receipt.state().clone());
                    Some(receipt)
                }
                super::StoreDisposition::Refused(reason) => {
                    if let Some(claim) = claim {
                        claim.before_rename_failure();
                    }
                    return Ok(super::PublicManifestCommit::Refused {
                        error: Box::new(SessionError::RecoveryStoreRefused(reason)),
                    });
                }
                super::StoreDisposition::RecoveryRequired(error) => {
                    return Ok(super::PublicManifestCommit::RecoveryRequired {
                        error: Box::new(SessionError::RecoveryStore(Box::new(error))),
                    });
                }
            },
            None => None,
        };
        self.lib_mut().tips.insert(scope, tip);
        self.commit_public_visibility_advance(scope, epoch);
        let result = if let Some(receipt) = receipt {
            match receipt.installed_blocking() {
                Ok(context) => {
                    self.lib_mut()
                        .tips
                        .get_mut(&scope)
                        .expect("source context installed")
                        .exact_context = context;
                    super::PublicManifestCommit::Durable
                }
                Err(error) => {
                    return Ok(super::PublicManifestCommit::RecoveryRequired {
                        error: Box::new(SessionError::RecoveryStore(Box::new(error))),
                    })
                }
            }
        } else {
            if let Err(error) = super::complete_native_transition(native_transition) {
                return Ok(super::PublicManifestCommit::RecoveryRequired {
                    error: Box::new(error),
                });
            }
            super::PublicManifestCommit::Ephemeral
        };
        if let Some(claim) = claim {
            claim.published();
        }
        Ok(result)
    }
}
