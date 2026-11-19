//! Single-admission preparation and watch tasks retain one execution cursor.

use tidepool_runtime::session::WorkbenchNotPublishedReason;

mod reload;

use super::*;
use crate::{OwnedWorkbenchCompletion, OwnedWorkbenchTask, WorkbenchAdvance, WorkbenchDispatch};

#[cfg(test)]
pub(super) mod counting_publication_tests;
#[cfg(test)]
mod model_tests;
#[cfg(test)]
mod publication_tests;

/// Source and tool owners admitted once for this hosted execution. Compiler
/// recipe observations are added by the workbench's original snapshot owner.
pub(crate) struct WorkbenchCompilationAuthority {
    source: crate::CheckpointSourceLayer,
    source_layers: Option<crate::ActorSourceLayerResolver>,
    // Keep the admitted implementation alive until this execution releases it.
    _installed_tools: Option<crate::InstalledToolLease>,
    authority_digest: [u8; 32],
}

impl WorkbenchCompilationAuthority {
    #[cfg(test)]
    pub(crate) fn for_test(context: ActorSessionContext) -> Arc<Self> {
        let source = match &context.source_layer {
            crate::ActorSourceRoots::Complete(source) => source.clone(),
            crate::ActorSourceRoots::Deployment(_) => crate::CheckpointSourceLayer::default(),
        };
        Self::issue(context, source, None, None)
            .expect("test actor has an unowned source baseline")
            .1
    }

    pub(crate) fn admit_request(
        context: ActorSessionContext,
        request: &crate::resident_workbench::ActorRequestSnapshot,
        layers: Option<&crate::ActorSourceLayerResolver>,
    ) -> Result<(ActorSessionContext, Arc<Self>), KernelInvocationFailure> {
        let installed = request.installation();
        let (mut context, authority) = Self::admit(
            context,
            installed.source().clone(),
            Some(installed.clone()),
            layers,
        )?;
        context.bootstrap_source =
            crate::resident_workbench::generation_admission::BootstrapSourceSelection::from_snapshot(request);
        Ok((context, authority))
    }

    pub(crate) fn admit(
        context: ActorSessionContext,
        source: crate::CheckpointSourceLayer,
        installed_tools: Option<crate::InstalledToolLease>,
        source_layers: Option<&crate::ActorSourceLayerResolver>,
    ) -> Result<(ActorSessionContext, Arc<Self>), KernelInvocationFailure> {
        let actor = context.actor;
        let reject = |detail| KernelInvocationFailure::Rejected {
            receipts: Vec::new(),
            actor,
            detail,
            diagnostic: None,
        };
        if let Some(layers) = source_layers {
            layers
                .validate_source_authority(&source)
                .map_err(|error| reject(format!("cannot admit source authority: {error}")))?;
        } else if source.is_owned() {
            return Err(reject(
                "no configured owner validates issued source authority".into(),
            ));
        }
        Self::issue(context, source, installed_tools, source_layers)
    }

    fn issue(
        context: ActorSessionContext,
        source: crate::CheckpointSourceLayer,
        installed_tools: Option<crate::InstalledToolLease>,
        source_layers: Option<&crate::ActorSourceLayerResolver>,
    ) -> Result<(ActorSessionContext, Arc<Self>), KernelInvocationFailure> {
        let actor = context.actor;
        let reject = |detail| KernelInvocationFailure::Rejected {
            receipts: Vec::new(),
            actor,
            detail,
            diagnostic: None,
        };
        let context = context
            .with_issued_source(&source)
            .map_err(|error| reject(format!("cannot select retained source authority: {error}")))?;
        if let Some(lease) = &installed_tools {
            if lease.actor() != actor || lease.source() != &source {
                return Err(reject(
                    "issued tool installation does not match admitted actor and source".into(),
                ));
            }
        }
        let mut digest = blake3::Hasher::new();
        let mut frame = |bytes: &[u8]| {
            digest.update(&(bytes.len() as u64).to_le_bytes());
            digest.update(bytes);
        };
        frame(b"exomonad-workbench-compilation-authority-v2");
        frame(&actor.id.0.to_le_bytes());
        frame(&actor.incarnation.0.to_le_bytes());
        frame(&source.semantic_digest());
        frame(context.haskell_effects_alias.expression().as_bytes());
        let type_imports = context.haskell_effects_alias.required_imports().specs();
        frame(&(type_imports.len() as u64).to_le_bytes());
        for import in type_imports {
            frame(import.as_bytes());
        }
        match &installed_tools {
            Some(lease) => {
                frame(b"issued-tool-lease");
                frame(&lease.source().semantic_digest());
                match lease.tools() {
                    Some(tools) => {
                        frame(b"installed-handler");
                        frame(&tools.install.to_le_bytes());
                        match tools.revision() {
                            Some(revision) => {
                                frame(b"revision");
                                frame(revision.as_bytes());
                            }
                            None => frame(b"no-revision"),
                        }
                    }
                    None => frame(b"no-handler"),
                }
            }
            None => frame(b"no-tool-lease"),
        }
        Ok((
            context,
            Arc::new(Self {
                source,
                source_layers: source_layers.cloned(),
                _installed_tools: installed_tools,
                authority_digest: *digest.finalize().as_bytes(),
            }),
        ))
    }

    pub(crate) fn source(&self) -> &crate::CheckpointSourceLayer {
        &self.source
    }

    pub(crate) fn toolset_source(&self) -> Result<crate::CheckpointSourceLayer, String> {
        match &self.source_layers {
            Some(layers) => layers.toolset_layer_from(&self.source),
            None if !self.source.is_owned() => Ok(crate::CheckpointSourceLayer::default()),
            None => Err("toolset preparation has no source owner".into()),
        }
    }

    pub(crate) fn fresh_toolset_source(
        &self,
        selected: &crate::CheckpointSourceLayer,
    ) -> Result<crate::CheckpointSourceLayer, String> {
        self.source_layers
            .as_ref()
            .ok_or("fresh installer preparation has no admitted source owner")?
            .fresh_toolset_layer_from(selected)
    }

    #[cfg(test)]
    fn installed_tools(&self) -> Option<&crate::InstalledToolLease> {
        self._installed_tools.as_ref()
    }

    pub(crate) fn authority_digest(&self) -> [u8; 32] {
        self.authority_digest
    }
}

/// Issued only from the actor owner's actual descriptor and selected plane.
/// It is retained with the original private execution, never rebuilt at resume.
pub(crate) struct WorkbenchPublicOwner {
    actor: ActorRef,
    placement: crate::ActorPlacement,
    readiness: Option<Arc<tidepool_runtime::session::RuntimeDurablePublicReadiness>>,
}

/// Prevalidated actor identity and placement for a prepared generation.
/// The runtime callback supplies the readiness of that same prepared scope.
pub(crate) struct PreparedWorkbenchGenerationOwner {
    actor: ActorRef,
    placement: crate::ActorPlacement,
}

impl PreparedWorkbenchGenerationOwner {
    pub(crate) fn bind(
        self,
        readiness: Option<Arc<tidepool_runtime::session::RuntimeDurablePublicReadiness>>,
    ) -> Arc<WorkbenchPublicOwner> {
        Arc::new(WorkbenchPublicOwner {
            actor: self.actor,
            placement: self.placement,
            readiness,
        })
    }
}

/// Plain resource owners retained by the existing native continuation entry.
/// No abort callback, session registry, or input-retirement callback belongs here.
pub(crate) struct ExecutionResourceOwners {
    _compilation: Option<Arc<WorkbenchCompilationAuthority>>,
    public: Arc<WorkbenchPublicOwner>,
    private: std::sync::OnceLock<Arc<tidepool_runtime::session::PrivateExecutionAdmission>>,
}

impl ExecutionResourceOwners {
    fn new(
        compilation: Arc<WorkbenchCompilationAuthority>,
        public: Arc<WorkbenchPublicOwner>,
    ) -> Arc<Self> {
        Arc::new(Self {
            _compilation: Some(compilation),
            public,
            private: std::sync::OnceLock::new(),
        })
    }

    fn for_inspection(public: Arc<WorkbenchPublicOwner>) -> Arc<Self> {
        Arc::new(Self {
            _compilation: None,
            public,
            private: std::sync::OnceLock::new(),
        })
    }

    pub(crate) fn authorizes_cleanup_context(&self, context: &ActorSessionContext) -> bool {
        let original = self.public.placement;
        context.actor == self.public.actor
            && context.placement.session == original.session
            && context.placement.resource_scope == original.resource_scope
            && (context.placement.lexical_scope == original.lexical_scope
                || self.private.get().is_some_and(|private| {
                    private.session() == context.placement.session
                        && private.private_scope() == context.placement.lexical_scope
                }))
    }

    pub(super) fn retain_private(
        &self,
        admission: Arc<tidepool_runtime::session::PrivateExecutionAdmission>,
    ) -> Result<(), ResidentActorWorkbenchError> {
        if self._compilation.is_none() {
            return Err(ResidentActorWorkbenchError::ActorProtocol(
                "inspection resources cannot admit a private authored execution".into(),
            ));
        }
        if admission.session() != self.public.placement.session
            || admission.public_scope() != self.public.placement.lexical_scope
        {
            return Err(ResidentActorWorkbenchError::ActorProtocol(
                "private resources differ from the original publication owner".into(),
            ));
        }
        if let Err(admission) = self.private.set(admission) {
            if !Arc::ptr_eq(
                self.private
                    .get()
                    .expect("original private owner already retained"),
                &admission,
            ) {
                return Err(ResidentActorWorkbenchError::ActorProtocol(
                    "execution cannot replace its original private resource owner".into(),
                ));
            }
        }
        Ok(())
    }
}

impl WorkbenchPublicOwner {
    pub(crate) fn issue(
        context: &ActorSessionContext,
        descriptor: &ActorDescriptor,
        readiness: Option<Arc<tidepool_runtime::session::RuntimeDurablePublicReadiness>>,
    ) -> Result<Arc<Self>, KernelInvocationFailure> {
        let refuse = |detail: &str| KernelInvocationFailure::Rejected {
            receipts: Vec::new(),
            actor: context.actor,
            detail: detail.into(),
            diagnostic: None,
        };
        if context.placement != descriptor.placement() {
            return Err(refuse(
                "publication owner differs from the admitted actor placement",
            ));
        }
        match (descriptor.persistence_policy(), readiness.as_ref()) {
            (crate::ActorPersistencePolicy::Ephemeral, None) => {}
            (crate::ActorPersistencePolicy::Durable, Some(native)) => {
                let owner = native.durable_owner();
                let expected = descriptor.actor_path().and_then(|path| {
                    tidepool_runtime::session::RecoveryPublicOwner::new(
                        path,
                        context.actor.incarnation.0,
                    )
                });
                if expected.as_ref() != Some(owner) {
                    return Err(refuse(
                        "durable publication owner differs from canonical actor identity",
                    ));
                }
                if native.session() != context.placement.session
                    || native.scope() != context.placement.lexical_scope
                    || !native.is_current()
                {
                    return Err(refuse(
                        "durable publication owner has no current native capability",
                    ));
                }
            }
            _ => {
                return Err(refuse(
                    "publication plane differs from requested persistence",
                ));
            }
        }
        Ok(Arc::new(Self {
            actor: context.actor,
            placement: context.placement,
            readiness,
        }))
    }

    /// Validate actor/session/resource and the native owner before publication.
    pub(crate) fn prepare_generation(
        context: &ActorSessionContext,
        descriptor: &ActorDescriptor,
        scope: &tidepool_runtime::session::RuntimeLexicalScopeLease,
        native_owner: Option<&tidepool_runtime::session::RecoveryPublicOwner>,
    ) -> Result<PreparedWorkbenchGenerationOwner, ResidentActorWorkbenchError> {
        let placement = descriptor.placement();
        if context.placement.session != placement.session
            || context.placement.resource_scope != placement.resource_scope
            || context.placement.lexical_scope != scope.scope()
        {
            return Err(ResidentActorWorkbenchError::ActorProtocol(
                "notebook generation differs from actor/session/resource authority".into(),
            ));
        }
        match (descriptor.persistence_policy(), native_owner) {
            (crate::ActorPersistencePolicy::Ephemeral, None) => {}
            (crate::ActorPersistencePolicy::Durable, Some(owner)) => {
                let expected = descriptor.actor_path().and_then(|path| {
                    tidepool_runtime::session::RecoveryPublicOwner::new(
                        path,
                        context.actor.incarnation.0,
                    )
                });
                if expected
                    != Some(owner.for_notebook_generation(
                        tidepool_runtime::session::NotebookGenerationId::INITIAL,
                    ))
                {
                    return Err(ResidentActorWorkbenchError::ActorProtocol(
                        "prepared generation has a foreign native actor owner".into(),
                    ));
                }
            }
            _ => {
                return Err(ResidentActorWorkbenchError::ActorProtocol(
                    "notebook generation persistence differs from actor".into(),
                ));
            }
        }
        Ok(PreparedWorkbenchGenerationOwner {
            actor: context.actor,
            placement: context.placement,
        })
    }

    pub(crate) fn native_readiness(
        &self,
    ) -> Option<Arc<tidepool_runtime::session::RuntimeDurablePublicReadiness>> {
        self.readiness.clone()
    }

    pub(crate) fn durable(&self) -> Option<&tidepool_runtime::session::RecoveryPublicOwner> {
        self.readiness.as_ref().map(|native| native.durable_owner())
    }
    #[cfg(test)]
    pub(crate) fn is_ready(&self) -> bool {
        self.readiness
            .as_ref()
            .is_none_or(|native| native.is_ready())
    }

    pub(crate) fn is_current(&self) -> bool {
        self.readiness
            .as_ref()
            .is_none_or(|native| native.is_current())
    }

    pub(crate) fn matches_context(&self, context: &ActorSessionContext) -> bool {
        self.actor == context.actor && self.placement == context.placement
    }

    pub(crate) fn actor(&self) -> ActorRef {
        self.actor
    }
    pub(crate) fn placement(&self) -> crate::ActorPlacement {
        self.placement
    }
}

struct OwnedExecution<H, O> {
    // Fenced steps transfer this allocation, including its linear boundary
    // custody. Polling and completion must not move the full cursor by value.
    state: Box<WorkbenchExecutionState>,
    workbench: Option<crate::ResidentActorWorkbench<H, O>>,
    private: Option<Arc<crate::resident_workbench::ExecutionPrivateScope>>,
    timing: Option<crate::call_timing::CallScope>,
    cleanup: crate::resident_workbench::NotebookExecutionGuard,
    resources: Arc<ExecutionResourceOwners>,
    observation: crate::ActorRuntimeObservationHandle,
    retirement: crate::RetainedActorExit,
}

impl<H, O> Drop for OwnedExecution<H, O> {
    fn drop(&mut self) {
        if let Some(binding) = &self.state.effects.context_binding {
            binding.cancel();
        }
        if let Some(model) = &self.state.effects.model {
            model.cancel();
        }
        // Lost actor tasks cannot admit further work. The original journal and
        // resource owners retain any cleanup that could not be observed.
        self.state.effects.invocation_work.close();
    }
}

pub(super) struct WorkbenchUnitStart {
    pub request: WorkbenchUnitStartRequest,
    pub span: tracing::Span,
}

pub(super) enum WorkbenchUnitStartRequest {
    InitialContext {
        dispatch: Arc<RootCustody>,
        input: serde_json::Value,
    },
    Tool {
        call: Arc<crate::resident_workbench::AdmittedToolCall>,
    },
    Prepared {
        block: ParsedBlock,
        item: crate::resident_workbench::PreparedCellItem,
    },
}

pub(super) async fn begin_unit<H, O>(
    workbench: &crate::ResidentActorWorkbench<H, O>,
    context: ActorSessionContext,
    start: WorkbenchUnitStart,
) -> Result<ResidentWorkbenchStep, ResidentActorWorkbenchError>
where
    H: DispatchEffect<O> + Send + 'static,
    O: OutputSink + Sync + 'static,
{
    async {
        match start.request {
            WorkbenchUnitStartRequest::InitialContext { dispatch, input } => {
                workbench
                    .begin_initial_context(context, dispatch, input)
                    .await
            }
            WorkbenchUnitStartRequest::Tool { call } => {
                workbench.begin_selected_tool(context, call).await
            }
            WorkbenchUnitStartRequest::Prepared { block, item } => {
                workbench
                    .begin_prepared_cell_item(context, block, item)
                    .await
            }
        }
    }
    .instrument(start.span)
    .await
}

pub(super) enum WorkbenchFragmentRequest {
    Scoped {
        fragment: ResidentWorkbenchFragment,
        outcome: ResidentOutcome,
        realm: RealmId,
    },
    ScopeStart {
        fragment: ResidentWorkbenchFragment,
        callback: RootCustody,
        realm: RealmId,
        token: i64,
        work: Arc<InvocationWork>,
    },
    ScopeResume {
        fragment: ResidentWorkbenchFragment,
        operation: futures_util::future::BoxFuture<
            'static,
            Result<ResidentOutcome, ResidentActorWorkbenchError>,
        >,
    },
    Settle {
        fragment: ResidentWorkbenchFragment,
        outcome: ResidentOutcome,
    },
    ReplyRejection {
        continuation: ResidentHole,
        error: crate::ReplyError,
    },
}

pub(super) enum WorkbenchFragmentAdvance {
    ScopeFailed {
        fragment: ResidentWorkbenchFragment,
        error: ResidentActorWorkbenchError,
    },
    Captured {
        fragment: ResidentWorkbenchFragment,
        boundary: ResidentActorBoundary,
    },
    Settled(ResidentWorkbenchStep),
    Resumed(ResidentOutcome),
}

/// Native settlement and boundary decoding wait only on the original checkout.
/// The actor applies the returned fragment or boundary under the same step fence.
pub(super) async fn advance_fragment<H, O>(
    workbench: &crate::ResidentActorWorkbench<H, O>,
    runner: &ResidentActorRunner<H, O>,
    context: ActorSessionContext,
    request: WorkbenchFragmentRequest,
) -> Result<WorkbenchFragmentAdvance, ResidentActorWorkbenchError>
where
    H: DispatchEffect<O> + Send + 'static,
    O: OutputSink + Sync + 'static,
{
    let scoped = match request {
        WorkbenchFragmentRequest::Scoped {
            fragment,
            outcome,
            realm,
        } => Some((fragment, Ok(outcome), Some(realm))),
        WorkbenchFragmentRequest::ScopeStart {
            fragment,
            callback,
            realm,
            token,
            work,
        } => Some((
            fragment,
            runner
                .run_owned_scope_callback(context.clone(), callback, realm, token, work)
                .await,
            Some(realm),
        )),
        WorkbenchFragmentRequest::ScopeResume {
            fragment,
            operation,
        } => {
            return Ok(match operation.await {
                Ok(outcome) => WorkbenchFragmentAdvance::Captured {
                    fragment,
                    boundary: ResidentActorBoundary::ScopeResumed { outcome },
                },
                Err(error) => WorkbenchFragmentAdvance::ScopeFailed { fragment, error },
            });
        }
        request => return advance_unscoped(workbench, runner, context, request).await,
    };
    let (fragment, outcome, realm) = scoped.expect("scoped request");
    let boundary = match outcome {
        Ok(outcome) => {
            runner
                .capture_boundary(context, outcome, realm.expect("body realm"))
                .await
        }
        Err(error) => Err(error),
    };
    Ok(match boundary {
        Ok(boundary) => WorkbenchFragmentAdvance::Captured { fragment, boundary },
        Err(error) => WorkbenchFragmentAdvance::ScopeFailed { fragment, error },
    })
}

async fn advance_unscoped<H, O>(
    workbench: &crate::ResidentActorWorkbench<H, O>,
    runner: &ResidentActorRunner<H, O>,
    context: ActorSessionContext,
    request: WorkbenchFragmentRequest,
) -> Result<WorkbenchFragmentAdvance, ResidentActorWorkbenchError>
where
    H: DispatchEffect<O> + Send + 'static,
    O: OutputSink + Sync + 'static,
{
    let step = match request {
        WorkbenchFragmentRequest::Settle { fragment, outcome } => {
            workbench
                .settle_item(context.clone(), fragment, outcome)
                .await?
        }
        WorkbenchFragmentRequest::Scoped { .. }
        | WorkbenchFragmentRequest::ScopeStart { .. }
        | WorkbenchFragmentRequest::ScopeResume { .. } => {
            unreachable!("scoped request routed before fragment settlement")
        }
        WorkbenchFragmentRequest::ReplyRejection {
            continuation,
            error,
        } => {
            return runner
                .resume_reply_rejection(context, continuation, error)
                .await
                .map(WorkbenchFragmentAdvance::Resumed);
        }
    };
    match step {
        ResidentWorkbenchStep::Running { fragment, outcome } => {
            let boundary = runner
                .capture_boundary(
                    context.clone(),
                    (*outcome).into(),
                    context.placement.resource_scope,
                )
                .await?;
            Ok(WorkbenchFragmentAdvance::Captured {
                fragment: *fragment,
                boundary,
            })
        }
        step => Ok(WorkbenchFragmentAdvance::Settled(step)),
    }
}

impl<H, O> OwnedExecution<H, O> {
    /// Blocking source checks keep the admitted execution's cleanup authority.
    fn spawn_blocking<T: Send + 'static>(
        &self,
        operation: impl FnOnce() -> T + Send + 'static,
    ) -> tokio::task::JoinHandle<T> {
        let (timing, cleanup) = self.scopes();
        cleanup.spawn_blocking(Some(timing), operation)
    }

    fn scopes(
        &self,
    ) -> (
        crate::call_timing::CallTimingRegistration,
        crate::resident_workbench::NotebookExecutionRegistration,
    ) {
        (
            self.timing
                .as_ref()
                .expect("one execution timing owner")
                .registration(),
            self.cleanup.registration(),
        )
    }
}

async fn join_execution_step<T>(
    running: impl std::future::Future<Output = T>,
    control: Arc<crate::WorkbenchExecutionControl>,
    retirement: crate::RetainedActorExit,
    model: Option<Arc<dyn crate::CellModelBinding>>,
) -> T {
    tokio::pin!(running);
    tokio::select! {
        completed = &mut running => completed,
        _ = control.wait_for_cancellation() => {
            if let Some(model) = &model { model.cancel(); }
            running.await
        }
        _ = retirement.wait_requested_shutdown() => {
            if let Some(model) = &model { model.cancel(); }
            control.request_cancellation();
            running.await
        }
    }
}

async fn settle_execution_owners<H, O>(
    owned: &mut OwnedExecution<H, O>,
) -> Result<(), KernelInvocationFailure>
where
    H: DispatchEffect<O> + Send + 'static,
    O: OutputSink + Sync + 'static,
{
    let control = owned
        .state
        .effects
        .control
        .as_ref()
        .expect("owned execution retains its original control");
    let abort_requested = control.cancellation_requested();
    let native_cleanup = if abort_requested {
        owned
            .workbench
            .as_ref()
            .expect("cancelled execution retains its native cleanup owner")
            .abort_notebook_continuations(
                owned.state.effects.context.clone(),
                owned.cleanup.registration(),
            )
            .await
    } else {
        Ok(())
    };
    // Native waits may already have acknowledged consuming their own hole.
    // The cell's reply still waits for its model invocation owner, including
    // callbacks abandoned by authored failure or a normal early return.
    let model_cleanup = match &owned.state.effects.model {
        Some(model) => model.settle().await,
        None => Ok(()),
    };
    let failures = native_cleanup
        .err()
        .map(|error| format!("native cleanup unconfirmed: {error}"))
        .into_iter()
        .chain(
            model_cleanup
                .err()
                .map(|error| format!("model cleanup unconfirmed: {error}")),
        )
        .collect::<Vec<_>>();
    if !failures.is_empty() {
        control.mark_unconfirmed();
        return Err(KernelInvocationFailure::CleanupUnconfirmed {
            source: None,
            publication: None,
            receipts: Vec::new(),
            actor: owned.state.effects.context.actor,
            detail: failures.join("; "),
        });
    }
    if abort_requested && control.cancellation_requested() {
        control.acknowledge_cancellation();
    }
    Ok(())
}

async fn settle_execution_finalization<H, O>(
    owned: &mut OwnedExecution<H, O>,
    environment: ResidentEnvironment<H, O>,
    finalization: WorkbenchFinalization,
) -> WorkbenchFinalizationResult
where
    H: DispatchEffect<O> + Send + 'static,
    O: OutputSink + Sync + 'static,
{
    let owners = settle_execution_owners(owned).await;
    // Invocation membership, reservations and checkpoint scopes keep their
    // own cleanup obligations even when native or model settlement refuses.
    let finalized = settle_workbench_finalization(environment, finalization).await;
    match owners {
        Ok(()) if finalized.cleanup_confirmed => finalized,
        Ok(()) => retain_cleanup_failure(
            owned.state.effects.context.actor,
            owned
                .state
                .effects
                .invocation_work
                .cleanup_observation()
                .and_then(|cleanup| cleanup.uncertainty())
                .unwrap_or_else(|| {
                    "notebook finalization retains unresolved checkpoint cleanup".into()
                }),
            finalized,
        ),
        Err(error) => {
            let (actor, detail) = match error {
                KernelInvocationFailure::CleanupUnconfirmed { actor, detail, .. } => {
                    (actor, detail)
                }
                other => (owned.state.effects.context.actor, other.to_string()),
            };
            retain_cleanup_failure(actor, detail, finalized)
        }
    }
}

pub(super) fn retain_cleanup_failure(
    actor: ActorRef,
    mut detail: String,
    finalized: WorkbenchFinalizationResult,
) -> WorkbenchFinalizationResult {
    let (receipts, publication, source) = match finalized.result {
        Ok(KernelStep::Continue(response) | KernelStep::ContinueLater(response))
        | Ok(KernelStep::Stop {
            output: response, ..
        }) => (response.items, response.publication, None),
        Err(error) => {
            detail.push_str(&format!("; workbench finalization: {error}"));
            (
                error.receipts().to_vec(),
                error.publication().cloned(),
                Some(Box::new(error)),
            )
        }
    };
    WorkbenchFinalizationResult {
        result: Err(KernelInvocationFailure::CleanupUnconfirmed {
            source,
            publication,
            actor,
            detail,
            receipts,
        }),
        cleanup_confirmed: false,
    }
}

impl<H, O> ResidentKernelBehavior<H, O>
where
    H: DispatchEffect<O> + Send + 'static,
    O: OutputSink + Sync + 'static,
{
    /// A typed task owns only this admitted execution. The scheduler fences its
    /// result before this synchronous application can touch actor-owned state.
    fn owned_step_task<T, Run, Apply>(
        owned: OwnedExecution<H, O>,
        run: Run,
        apply: Apply,
    ) -> OwnedWorkbenchTask<Self>
    where
        T: Send + 'static,
        Run: for<'a> FnOnce(&'a mut OwnedExecution<H, O>) -> futures_util::future::BoxFuture<'a, T>
            + Send
            + 'static,
        Apply: FnOnce(
                &mut Self,
                &KernelContext,
                OwnedExecution<H, O>,
                T,
            ) -> Result<WorkbenchAdvance<Self>, KernelInvocationFailure>
            + Send
            + 'static,
    {
        #[cfg(test)]
        tracing::trace!(
            target: "exomonad_actor::async_layout",
            output = std::any::type_name::<T>(),
            output_bytes = std::mem::size_of::<T>(),
            run_bytes = std::mem::size_of_val(&run),
            apply_bytes = std::mem::size_of_val(&apply),
            owned_bytes = std::mem::size_of::<OwnedExecution<H, O>>(),
            "actor async step layout"
        );
        OwnedWorkbenchTask::new(Box::pin(Self::run_owned_step(owned, run, apply)))
    }

    async fn run_owned_step<T, Run, Apply>(
        mut owned: OwnedExecution<H, O>,
        run: Run,
        apply: Apply,
    ) -> OwnedWorkbenchCompletion<Self>
    where
        T: Send + 'static,
        Run: for<'a> FnOnce(&'a mut OwnedExecution<H, O>) -> futures_util::future::BoxFuture<'a, T>
            + Send
            + 'static,
        Apply: FnOnce(
                &mut Self,
                &KernelContext,
                OwnedExecution<H, O>,
                T,
            ) -> Result<WorkbenchAdvance<Self>, KernelInvocationFailure>
            + Send
            + 'static,
    {
        let cell_span = owned.state.cell_span.clone();
        async move {
            let (timing, cleanup) = owned.scopes();
            let span = owned
                .state
                .cursor
                .after_tool
                .as_ref()
                .map(|slot| slot.span.clone())
                .unwrap_or_else(tracing::Span::none);
            let retirement = owned.retirement.clone();
            let model = owned.state.effects.model.clone();
            let control = owned
                .state
                .effects
                .control
                .as_ref()
                .expect("execution retains its cancellation owner")
                .clone();
            let completed = {
                let operation = run(&mut owned).instrument(span);
                let running = crate::resident_workbench::with_execution_control(
                    control.clone(),
                    timing.scope(cleanup.scope(operation)),
                );
                join_execution_step(running, control.clone(), retirement, model.clone()).await
            };
            OwnedWorkbenchCompletion::advance(move |behavior: &mut Self, kernel| {
                let cell_span = owned.state.cell_span.clone();
                let (timing, cleanup) = owned.scopes();
                cell_span.in_scope(|| {
                    timing.sync_scope(|| {
                        cleanup.sync_scope(|| apply(behavior, kernel, owned, completed))
                    })
                })
            })
        }
        .instrument(cell_span)
        .await
    }

    pub(super) fn dispatch_owned_workbench(
        &mut self,
        kernel: &KernelContext,
        invocation: crate::ActorWorkbenchInvocation,
        control: Option<Arc<crate::WorkbenchExecutionControl>>,
    ) -> WorkbenchDispatch<Self> {
        let admitted =
            match self.preflight_workbench(kernel.identity(), invocation, control.clone()) {
                Ok(WorkbenchPreflight::Admitted(admitted)) => admitted,
                Ok(WorkbenchPreflight::Retained(reply)) => {
                    return terminal_task(reply.map(KernelStep::Continue));
                }
                Err(error) => return not_admitted_task(control.as_deref(), error),
            };
        let WorkbenchAdmission {
            current_builtin,
            issued_snapshot,
            initial_context,
            context,
            request,
            compilation_authority,
            public_owner,
            operation,
            admitted_source,
            capture,
            context_binding,
            control,
            invocation,
            ..
        } = admitted;
        let inspection = current_builtin.then(|| {
            let arguments = request
                .tool_call()
                .expect("issued status request")
                .arguments
                .clone();
            crate::status_tool::parse(arguments)
        });
        if inspection.is_none() && compilation_authority.is_none() {
            return not_admitted_task(
                control.as_deref(),
                KernelInvocationFailure::Rejected {
                    receipts: Vec::new(),
                    actor: context.actor,
                    detail: "authored execution has no compilation authority".into(),
                    diagnostic: None,
                },
            );
        }
        let Some(workbench) = self.active_workbench() else {
            return not_admitted_task(
                control.as_deref(),
                KernelInvocationFailure::Rejected {
                    receipts: Vec::new(),
                    actor: context.actor,
                    detail: "actor application has no active Haskell workbench".into(),
                    diagnostic: None,
                },
            );
        };
        let workbench = match &compilation_authority {
            Some(authority) => workbench.with_compilation_authority(authority.clone()),
            None => workbench,
        };
        let workbench = workbench.with_json_input(
            request
                .input
                .as_ref()
                .map(tidepool_runtime::session::normalize_workbench_input),
        );
        let execution = request.execution_id().cloned();
        let replay_request = execution.as_ref().map(|_| request.clone());
        let reservation_owner = RequestReservationOwner::Workbench {
            execution: execution.unwrap_or_else(|| {
                WorkbenchExecutionId::from_digest(*uuid::Uuid::new_v4().as_bytes())
            }),
            attempt: crate::request::WorkbenchReservationAttempt::fresh(),
        };
        let model = if inspection.is_none() {
            self.environment.cell_model_factory.as_ref().map(|factory| {
                let RequestReservationOwner::Workbench { execution, .. } = &reservation_owner
                else {
                    unreachable!("workbench admission retains its execution identity")
                };
                factory.bind(
                    execution,
                    tidepool_repr::PrincipalId::from(context.actor),
                    &self.descriptor,
                    context_binding.clone(),
                )
            })
        } else {
            None
        };
        let admit_inspection = || {
            let work = InvocationWork::new_neutral(context.actor, reservation_owner.clone());
            let mut journal = self.workbench_executions.lock();
            if let Some(execution) = request.execution_id() {
                journal.begin(execution, request.clone(), invocation.as_ref());
                journal.bind_provider_finalization(
                    execution,
                    invocation.as_ref(),
                    control.as_ref(),
                );
            }
            journal.retain_invocation_work(
                work.clone(),
                request.execution_id(),
                invocation.as_ref(),
            );
            work
        };
        let invocation_work = if inspection.is_some() {
            admit_inspection()
        } else {
            match WorkbenchExecutions::admit_source_invocation(
                &self.workbench_executions,
                context.actor,
                reservation_owner.clone(),
                context.source_dependency().clone(),
                &request,
                invocation.as_ref(),
                control.as_ref(),
            ) {
                Ok(work) => work,
                Err(error) => {
                    return not_admitted_task(
                        control.as_deref(),
                        Self::tool_invocation_failure(
                            context.actor,
                            ResidentActorWorkbenchError::SourceAdmission(error),
                        ),
                    );
                }
            }
        };
        let kind = request
            .tool_call()
            .map(|call| call.name.clone())
            .unwrap_or_else(|| "cell".into());
        let (actor, incarnation) = actor_address(context.actor);
        let timing = crate::call_timing::CallScope::for_execution(
            kind,
            actor as u64,
            incarnation as u64,
            request.execution_id().cloned(),
        );
        let resources = match compilation_authority {
            Some(authority) => ExecutionResourceOwners::new(authority, public_owner),
            None => ExecutionResourceOwners::for_inspection(public_owner),
        };
        let control = Some(control.unwrap_or_else(crate::WorkbenchExecutionControl::untracked));
        let display_receipt_owner = request.execution_id().and_then(|execution| {
            self.workbench_executions
                .lock()
                .display_receipt_owner(execution, invocation.as_ref())
        });
        if let Some(owner) = &display_receipt_owner {
            control
                .as_ref()
                .expect("original execution control")
                .bind_receipt_owner(owner.clone());
        }
        let abandoned_environment = self.environment.clone();
        let abandoned_kernel = kernel.clone();
        let abandoned_work = invocation_work.clone();
        let runtime = tokio::runtime::Handle::current();
        let cleanup = match workbench.notebook_cleanup_owner(
            &context,
            control
                .as_ref()
                .expect("original execution control")
                .publication_decision(),
            invocation_work.clone(),
            resources.clone(),
            workbench
                .compiler_scope(crate::resident_workbench::CompilerCloseOwner::Invocation {
                    work: invocation_work.clone(),
                    control: control.clone(),
                })
                .with_source_dependency(context.source_dependency()),
            Arc::new(move || {
                let abandoned_work = abandoned_work.clone();
                let abandoned_environment = abandoned_environment.clone();
                let abandoned_kernel = abandoned_kernel.clone();
                runtime.spawn(async move {
                    abandoned_work
                        .cleanup_abandoned(&abandoned_environment, &abandoned_kernel)
                        .await;
                });
            }),
        ) {
            Ok(cleanup) => cleanup,
            Err(error) => {
                return terminal_task(Err(Self::tool_invocation_failure(context.actor, error)));
            }
        };
        let owned = OwnedExecution {
            observation: self.runtime_observation.clone(),
            retirement: kernel.retained_exit(),
            state: Box::new(WorkbenchExecutionState {
                cell_span: cell_execution_span(&context, &request),
                effects: WorkbenchEffectState {
                    supersession: None,
                    callback_scope: None,
                    issued_snapshot,
                    lifecycle: self.lifecycle.clone(),
                    initial_context,
                    display_receipt_owner,
                    context: context.clone(),
                    public_visibility: None,
                    control,
                    model,
                    context_binding,
                    operation,
                    admitted_source,
                    reservation_owner,
                    invocation_work,
                    publication: CheckpointPublication::Workbench {
                        boundary: request.checkpoint_boundary().cloned(),
                        capture,
                    },
                    after_tool_active: false,
                    terminal_transfer: None,
                },
                request,
                replay_request,
                invocation,
                cursor: WorkbenchCursor::default(),
            }),
            workbench: Some(workbench),
            private: None,
            timing: Some(timing),
            cleanup,
            resources,
        };
        if let Some(inspection) = inspection {
            return WorkbenchDispatch::Owned(match inspection {
                Ok(query) => self.owned_inspection_task(kernel, owned, query),
                Err(error) => Self::finish_owned_task(
                    owned,
                    Err(workbench_failure(
                        &[],
                        0,
                        1,
                        ResidentActorWorkbenchError::ActorProtocol(error.to_string()),
                    )),
                ),
            });
        }
        let runner = self.environment.runner.clone();
        WorkbenchDispatch::Owned(Self::owned_step_task(
            owned,
            move |owned| {
                Box::pin(async move {
                    let decision = owned
                        .state
                        .effects
                        .control
                        .as_ref()
                        .expect("owned execution retains its original control")
                        .publication_decision();
                    let observation = owned
                        .workbench
                        .as_ref()
                        .expect("original source-authorized workbench precedes admission")
                        .capture_observation_scaffold(&context)
                        .await?;
                    tracing::info!(target: "exomonad_actor::workbench_phase", actor = %context.actor, phase = "private_begin_started", "workbench phase");
                    let private = Arc::new(
                        runner
                            .begin_private_execution(
                                context,
                                owned.resources.public.clone(),
                                decision,
                                Some(observation),
                            )
                            .await?,
                    );
                    tracing::info!(target: "exomonad_actor::workbench_phase", actor = %owned.state.effects.context.actor, phase = "private_begin_completed", "workbench phase");
                    owned.resources.retain_private(private.admission.clone())?;
                    owned.state.effects.callback_scope =
                        Some(private.admission.retained_lexical_scope());
                    owned.state.effects.public_visibility = Some(private.admitted_public.clone());
                    owned.state.effects.context.placement.lexical_scope = private.private_scope;
                    let workbench = owned
                        .workbench
                        .take()
                        .expect("original workbench is installed once");
                    owned.workbench = Some(workbench.with_private_execution(private.clone()));
                    owned.private = Some(private);
                    tracing::info!(target: "exomonad_actor::workbench_phase", actor = %owned.state.effects.context.actor, phase = "cell_prepare_started", "workbench phase");
                    let cell = match owned.state.request.cell_source() {
                        Some(source) => Some(
                            owned
                                .workbench
                                .as_ref()
                                .expect("original workbench retains its private owner")
                                .prepare_cell(
                                    owned.state.effects.context.clone(),
                                    source.to_owned(),
                                )
                                .await,
                        ),
                        None => None,
                    };
                    tracing::info!(target: "exomonad_actor::workbench_phase", actor = %owned.state.effects.context.actor, phase = "cell_prepare_completed", "workbench phase");
                    Ok::<_, ResidentActorWorkbenchError>(cell)
                })
            },
            |behavior, _kernel, mut owned, prepared| {
                let cell = match prepared {
                    Ok(cell) => cell,
                    Err(error) => {
                        return Ok(WorkbenchAdvance::Park(Self::finish_owned_task(
                            owned,
                            Err(workbench_failure(&[], 0, 1, error)),
                        )));
                    }
                };
                if let Some(cell) = cell {
                    match install_cell_preparation(
                        &mut owned.state.request,
                        &mut owned.state.cursor,
                        cell,
                    ) {
                        Ok(Some(step)) => {
                            return Ok(WorkbenchAdvance::Park(Self::finish_owned_task(
                                owned,
                                Ok(step),
                            )));
                        }
                        Err(error) => {
                            return Ok(WorkbenchAdvance::Park(Self::finish_owned_task(
                                owned,
                                Err(error),
                            )));
                        }
                        Ok(None) => {}
                    }
                } else {
                    owned.state.cursor.preparation_done = true;
                }
                behavior.runtime_observation.publish_workbench_posture(
                    crate::ActorWorkbenchPosture::RunningUnit {
                        input_unit_index: 0,
                        total: owned.state.request.items.len(),
                    },
                );
                Ok(WorkbenchAdvance::Park(Self::continue_owned_task(owned)))
            },
        ))
    }

    fn owned_inspection_task(
        &self,
        kernel: &KernelContext,
        owned: OwnedExecution<H, O>,
        query: crate::status_tool::StatusQuery,
    ) -> OwnedWorkbenchTask<Self> {
        use crate::status_tool::StatusView as View;
        use inspection_wait::{InspectionRequest, InspectionResult};
        let view = query.view();
        let after = query.after().cloned();
        let operation = query.into_operation();
        let actor = owned.state.effects.context.actor;
        let operation_reader = self.environment.operation_reader.clone();
        let source_inspection = self.environment.source_inspection.clone();
        let installed_tools = self.installed_tools.clone();
        let source_observation = self.runtime_observation.clone();
        let issued_source = owned.state.effects.issued_snapshot.clone();
        let kernel = kernel.clone();
        let status = match view {
            View::Changed => Some((StatusView::Concise, true)),
            View::Summary => Some((StatusView::Concise, false)),
            View::Detailed => Some((StatusView::Expanded, false)),
            View::Lineage => Some((StatusView::Lineage, false)),
            View::Trace => Some((StatusView::Trace, false)),
            View::Watches => Some((StatusView::Watches, false)),
            _ => None,
        };
        let candidates = if view == View::Live {
            self.environment
                .commands
                .snapshot()
                .iter()
                .flat_map(|job| std::iter::once(job.owner).chain(job.observers.iter().copied()))
                .collect()
        } else {
            self.environment.actors.lock().keys().copied().collect()
        };
        Self::owned_step_task(
            owned,
            move |owned| {
                Box::pin(async move {
                    if view == View::Revisions {
                        source_effect::refresh_source_observation(
                            source_inspection,
                            installed_tools,
                            source_observation,
                            issued_source,
                        )
                        .await;
                    }
                    if let Some(operation) = operation {
                        let inspected = match operation_reader {
                            Some(reader) => reader(actor, operation)
                                .await
                                .map(|value| Some(InspectionResult::Rendered(value.to_string())))
                                .map_err(|error| {
                                    ResidentActorWorkbenchError::ActorProtocol(error.to_string())
                                }),
                            None => Err(ResidentActorWorkbenchError::ActorProtocol(
                                "operation observation owner is unavailable".into(),
                            )),
                        };
                        return (
                            inspected,
                            Ok(std::collections::HashSet::new()),
                            Ok(std::collections::HashSet::new()),
                        );
                    }
                    let (observable, descendants) = if let Some((status, _)) = status {
                        Self::status_observations(&kernel, actor, candidates, status).await
                    } else if view == View::Revisions {
                        (
                            Ok(std::collections::HashSet::new()),
                            Self::creation_descendants(&kernel, actor, candidates).await,
                        )
                    } else if view == View::Live {
                        (
                            observable_actors(&kernel, actor, candidates).await,
                            Ok(std::collections::HashSet::new()),
                        )
                    } else {
                        (
                            Ok(std::collections::HashSet::new()),
                            Ok(std::collections::HashSet::new()),
                        )
                    };
                    let request = match view {
                        View::Recovery => Some(InspectionRequest::Recovery),
                        View::Bindings => Some(InspectionRequest::Bindings),
                        View::Live => Some(InspectionRequest::Live),
                        _ => None,
                    };
                    let inspected = match request {
                        Some(request) => inspection_wait::inspect(
                            owned
                                .workbench
                                .as_ref()
                                .expect("inspection retains original workbench"),
                            owned.state.effects.context.clone(),
                            request,
                        )
                        .await
                        .map(Some),
                        None => Ok(None),
                    };
                    (inspected, observable, descendants)
                })
            },
            move |behavior, _kernel, owned, (inspected, observable, descendants)| {
                let result = inspected
                    .map(|inspected| {
                        let output = match inspected {
                            Some(InspectionResult::Rendered(output)) => output,
                            Some(InspectionResult::Live(bindings)) => {
                                behavior.live_status_text_observed(actor, &bindings, &observable)
                            }
                            None => match status {
                                Some((view, changes_only)) => behavior.status_text_observed(
                                    actor,
                                    view,
                                    changes_only,
                                    &observable,
                                    &descendants,
                                ),
                                None if view == View::Operation => {
                                    behavior.operation_references_text(after.as_ref())
                                }
                                None => {
                                    let revisions = descendants.as_ref().map(|descendants| {
                                        behavior.revision_identities_observed(actor, descendants)
                                    });
                                    behavior.revisions_status_text_observed(
                                        actor,
                                        revisions.as_ref().map_err(|error| *error),
                                    )
                                }
                            },
                        };
                        KernelStep::Continue(workbench_response(
                            WorkbenchRunStatus::Committed,
                            vec![WorkbenchItemReceipt {
                                after_tool: None,
                                presentation: None,
                                diagnostics: Vec::new(),
                                index: 0,
                                kind: None,
                                span: None,
                                source_items: Vec::new(),
                                status: WorkbenchItemStatus::Committed,
                                output,
                                value: None,
                                warnings: Vec::new(),
                                installed_bindings: Vec::new(),
                                operations: Vec::new(),
                                terminal_transfer: None,
                                failure_layer: None,
                            }],
                            1,
                            1,
                            None,
                        ))
                    })
                    .map_err(|error| workbench_failure(&[], 0, 1, error));
                Ok(WorkbenchAdvance::Park(Self::finish_owned_task(
                    owned, result,
                )))
            },
        )
    }

    /// The existing serial driver keeps all unconverted handlers and terminal
    /// cleanup. It resumes this same cursor and yields its captured effect wait.
    fn continue_owned_task(mut owned: OwnedExecution<H, O>) -> OwnedWorkbenchTask<Self> {
        OwnedWorkbenchTask::new(Box::pin(async move {
            OwnedWorkbenchCompletion::advance_async(move |behavior: &mut Self, kernel| {
                Box::pin(async move {
                    let (timing, cleanup) = owned.scopes();
                    let result = {
                        let model = owned.state.effects.model.clone();
                        let control = owned
                            .state
                            .effects
                            .control
                            .clone()
                            .expect("original cancellation owner");
                        let retirement = owned.retirement.clone();
                        let advance = crate::resident_workbench::with_execution_control(
                            control.clone(),
                            timing.scope(cleanup.scope(behavior.execute_workbench(
                                kernel,
                                &mut owned.state,
                                owned.workbench.as_ref(),
                            ))),
                        );
                        tokio::pin!(advance);
                        tokio::select! {
                            biased;
                            result = &mut advance => result,
                            _ = control.wait_for_cancellation() => {
                                if let Some(model) = &model { model.cancel(); }
                                advance.await
                            },
                            _ = retirement.wait_requested_shutdown() => {
                                if let Some(model) = &model { model.cancel(); }
                                control.request_cancellation_with_cause(crate::WorkbenchCancellationCause::Retirement);
                                advance.await
                            },
                        }
                    };
                    let task = match result {
                        Ok(WorkbenchRunAdvance::ParkEffect) => {
                            behavior.owned_effect_task(owned, kernel.clone())
                        }
                        Ok(WorkbenchRunAdvance::ParkGreen) => behavior.owned_green_task(owned),
                        Ok(WorkbenchRunAdvance::ParkUnit) => Self::owned_unit_task(owned),
                        Ok(WorkbenchRunAdvance::ParkNative) => behavior.owned_fragment_task(owned),
                        Ok(WorkbenchRunAdvance::ParkAfterToolStart) => {
                            Self::begin_owned_after_tool_task(owned)
                        }
                        Ok(WorkbenchRunAdvance::ParkAfterToolFinish) => {
                            behavior.finish_owned_after_tool_task(owned, kernel.clone())
                        }
                        result => {
                            let result = result.map(|advance| match advance {
                                WorkbenchRunAdvance::Complete(step) => step,
                                _ => unreachable!("owned execution yielded above"),
                            });
                            return Self::begin_owned_finalization(behavior, kernel, owned, result);
                        }
                    };
                    Ok(WorkbenchAdvance::Park(task))
                })
            })
        }))
    }

    fn owned_unit_task(mut owned: OwnedExecution<H, O>) -> OwnedWorkbenchTask<Self> {
        let start = owned
            .state
            .cursor
            .starting
            .take()
            .expect("one native unit is captured before its checkout");
        Self::owned_step_task(
            owned,
            move |owned| {
                let context = owned.state.effects.context.clone();
                let workbench = owned
                    .workbench
                    .as_ref()
                    .expect("native unit retains original admitted workbench");
                Box::pin(begin_unit(workbench, context, start))
            },
            |_behavior, _kernel, mut owned, started| {
                assert!(
                    owned.state.cursor.started.is_none(),
                    "one native result per unit"
                );
                owned.state.cursor.started = Some(started);
                Ok(WorkbenchAdvance::Park(Self::continue_owned_task(owned)))
            },
        )
    }

    fn begin_owned_after_tool_task(mut owned: OwnedExecution<H, O>) -> OwnedWorkbenchTask<Self> {
        let budget = owned
            .state
            .cursor
            .after_tool
            .as_ref()
            .expect("original slot budget")
            .frame
            .remaining_display_budget();
        owned.state.cursor.unit.display_budget.explicit =
            owned.state.cursor.unit.display_budget.explicit.min(budget);
        Self::owned_step_task(
            owned,
            |owned| {
                let context = owned.state.effects.context.clone();
                let frame = &owned
                    .state
                    .cursor
                    .after_tool
                    .as_ref()
                    .expect("one admitted after-tool frame")
                    .frame;
                let workbench = owned
                    .workbench
                    .as_ref()
                    .expect("original admitted workbench");
                Box::pin(after_tool_wait::prepare(frame, workbench, context))
            },
            |_behavior, _kernel, mut owned, result| {
                owned
                    .state
                    .cursor
                    .after_tool
                    .as_mut()
                    .expect("same after-tool frame")
                    .prepared = Some(result);
                Ok(WorkbenchAdvance::Park(Self::continue_owned_task(owned)))
            },
        )
    }

    fn finish_owned_after_tool_task(
        &self,
        mut owned: OwnedExecution<H, O>,
        kernel: KernelContext,
    ) -> OwnedWorkbenchTask<Self> {
        let answer = owned
            .state
            .cursor
            .after_tool
            .as_mut()
            .expect("one completed after-tool invocation")
            .answer
            .take()
            .expect("one after-tool answer");
        Self::owned_step_task(
            owned,
            move |owned| {
                let context = owned.state.effects.context.clone();
                let registration = owned.cleanup.registration();
                let workbench = owned
                    .workbench
                    .as_ref()
                    .expect("original admitted workbench");
                Box::pin(async move {
                    if matches!(&answer, WorkbenchAfterToolAnswer::Finished(Err(_))) {
                        let aborted = tokio::select! {
                            aborted = workbench.abort_notebook_continuations(context.clone(), registration) => aborted,
                            terminal = kernel.wait_requested_shutdown() => Err(ResidentActorWorkbenchError::ActorProtocol(
                                format!("after-tool cleanup remains unconfirmed during actor retirement: {}", terminal.summary)
                            )),
                        };
                        if let Err(error) = aborted {
                            return (answer, Err(error));
                        }
                    }
                    (answer, Ok(()))
                })
            },
            |behavior, _kernel, mut owned, (answer, cleanup)| {
                let mut slot = owned
                    .state
                    .cursor
                    .after_tool
                    .take()
                    .expect("same after-tool invocation");
                owned.state.effects.after_tool_active = false;
                owned.state.cursor.running = None;
                if let Err(error) = &cleanup {
                    tracing::warn!(actor = %slot.frame.actor(), ordinal = slot.frame.ordinal(),
                        %error, "after-tool presentation cleanup failed");
                }
                slot.receipt.after_tool = behavior.retain_after_tool(&slot.frame, answer, cleanup);
                super::merge_retained_bindings(
                    &mut slot.receipt,
                    &owned.state.cursor.unit.recovered_bindings,
                );
                owned.state.cursor.completed = Some(slot.receipt);
                Ok(WorkbenchAdvance::Park(Self::continue_owned_task(owned)))
            },
        )
    }

    pub(super) fn retain_after_tool(
        &mut self,
        frame: &after_tool_wait::AfterToolFrame,
        answer: WorkbenchAfterToolAnswer,
        cleanup: Result<(), ResidentActorWorkbenchError>,
    ) -> Option<tidepool_runtime::session::workbench::WorkbenchAfterTool> {
        use crate::after_tool::{Annotation, Disposition, Invocation};
        use tidepool_runtime::session::workbench::{
            WorkbenchAfterTool, WorkbenchAfterToolAnnotation as Retained,
        };
        let failed = |reason: String| {
            (
                Some(Retained::Failed {
                    reason: reason.clone(),
                }),
                Disposition::Failed(reason),
            )
        };
        let (annotation, disposition) = match answer {
            WorkbenchAfterToolAnswer::Skipped(reason) => (
                Some(Retained::Skipped { reason }),
                Disposition::Skipped(reason),
            ),
            WorkbenchAfterToolAnswer::Finished(answer) => match answer {
                Err(error) if error.failure_facts().fallback().is_observation_budget() => {
                    let reason =
                        "tool result too large for the slot to relay through its own effects"
                            .to_owned();
                    (
                        Some(Retained::Abstained {
                            reason: reason.clone(),
                        }),
                        Disposition::Abstained(reason),
                    )
                }
                Err(error) => failed(crate::after_tool::compact_reason(&error.to_string())),
                Ok(_) if cleanup.is_err() => failed(crate::after_tool::compact_reason(
                    &cleanup.unwrap_err().to_string(),
                )),
                Ok(Annotation::Nothing) => (None, Disposition::Silent),
                Ok(Annotation::Abstained(reason)) => (
                    Some(Retained::Abstained {
                        reason: reason.clone(),
                    }),
                    Disposition::Abstained(reason),
                ),
                Ok(Annotation::Annotated(text)) => {
                    (Some(Retained::Annotated { text }), Disposition::Annotated)
                }
                Ok(Annotation::Pruned { text, handle }) if frame.accepts_handle(&handle) => (
                    Some(Retained::Pruned {
                        text,
                        handle: handle.clone(),
                    }),
                    Disposition::Pruned(handle),
                ),
                Ok(Annotation::Pruned { .. }) => {
                    failed("pruning requires the exact available result handle".into())
                }
            },
        };
        let elapsed = frame.entered().elapsed();
        let event = match disposition {
            Disposition::Skipped(_) => "after-tool slot skipped",
            _ => "after-tool slot invoked",
        };
        tracing::info!(actor = %frame.actor(), tool = %frame.call().name,
            ordinal = frame.ordinal(), elapsed_ms = elapsed.as_millis(),
            disposition = ?disposition, "{event}");
        self.after_tool.record(Invocation {
            ordinal: frame.ordinal(),
            tool: frame.call().name.clone(),
            elapsed,
            provenance: frame.provenance(),
            disposition,
        });
        annotation.map(|annotation| WorkbenchAfterTool {
            ordinal: frame.ordinal(),
            revision: frame.revision().into(),
            provenance: frame.provenance(),
            annotation,
        })
    }

    fn owned_fragment_task(&self, mut owned: OwnedExecution<H, O>) -> OwnedWorkbenchTask<Self> {
        let request = owned
            .state
            .cursor
            .running
            .as_mut()
            .expect("native advance retains its original fragment cursor")
            .native_start
            .take()
            .expect("one captured native advance");
        let environment = self.environment.clone();
        Self::owned_step_task(
            owned,
            move |owned| {
                let context = owned.state.effects.context.clone();
                let workbench = owned
                    .workbench
                    .as_ref()
                    .expect("native advance retains original admitted workbench");
                let execution = &mut owned
                    .state
                    .cursor
                    .running
                    .as_mut()
                    .expect("original fragment execution")
                    .execution;
                Box::pin(async move {
                    execution
                        .native(&environment, &context)
                        .advance_fragment(workbench, request)
                        .await
                })
            },
            |_behavior, _kernel, mut owned, result| {
                let current = owned
                    .state
                    .cursor
                    .running
                    .as_mut()
                    .expect("same native fragment cursor after fenced completion");
                assert!(
                    current.native_result.is_none(),
                    "one native result per advance"
                );
                current.native_result = Some(result);
                Ok(WorkbenchAdvance::Park(Self::continue_owned_task(owned)))
            },
        )
    }

    fn owned_effect_task(
        &self,
        mut owned: OwnedExecution<H, O>,
        kernel: KernelContext,
    ) -> OwnedWorkbenchTask<Self> {
        let pending = owned
            .state
            .cursor
            .running
            .as_mut()
            .expect("effect wait retains running fragment")
            .parked_effect
            .take()
            .expect("one captured effect wait");
        let pending = match pending.wait {
            OwnedWorkbenchWait::Display {
                boundary,
                allowance,
                operation,
            } => {
                let environment = self.environment.clone();
                let context = owned.state.effects.context.clone();
                return Self::owned_step_task(
                    owned,
                    move |owned| {
                        Box::pin(async move {
                            let cursor = &mut owned.state.cursor;
                            let current = cursor.running.as_mut().expect("same display fragment");
                            let receipt = DisplayReceiptSubmission {
                                owner: owned.state.effects.display_receipt_owner.clone(),
                                settlement: current
                                    .inflight_effect
                                    .as_ref()
                                    .expect("captured display effect")
                                    .display_settlement
                                    .clone(),
                                fragment: current
                                    .fragment
                                    .as_mut()
                                    .expect("display owns its fragment"),
                                remaining: &mut cursor.unit.display_budget.explicit,
                            };
                            let prepared = current
                                .execution
                                .native(&environment, &context)
                                .prepare_display(
                                    boundary,
                                    allowance,
                                    operation,
                                    Some(receipt),
                                    crate::request::sources::CallbackExecution::capture(
                                        context.clone(),
                                        owned.state.effects.issued_snapshot.clone(),
                                        owned.state.effects.callback_scope.clone(),
                                    ),
                                )
                                .await;
                            if let Ok((_, Some(display))) = &prepared {
                                let cursor = &mut owned.state.cursor;
                                let current =
                                    cursor.running.as_mut().expect("same display fragment");
                                current
                                    .inflight_effect
                                    .as_mut()
                                    .expect("captured display effect")
                                    .display = Some(display.clone());
                                let rendered = display.text.clone();
                                if !rendered.is_empty() {
                                    cursor
                                        .unit
                                        .effect_output
                                        .push(WorkbenchEffectOutput::Explicit(rendered));
                                }
                            }
                            prepared
                        })
                    },
                    move |behavior, kernel, mut owned, prepared| match prepared {
                        Ok((boundary, display)) => {
                            let context = &owned.state.effects.context;
                            let runner = behavior.environment.runner.clone();
                            let context = context.clone();
                            let operation: futures_util::future::BoxFuture<
                                'static,
                                Result<ResidentOutcome, ResidentActorWorkbenchError>,
                            > = match boundary {
                                ResidentActorBoundary::DisplayAllowanceGranted {
                                    continuation,
                                    allowance,
                                } => Box::pin(async move {
                                    runner.resume_value(context, continuation, allowance).await
                                }),
                                ResidentActorBoundary::DisplayPublished {
                                    continuation,
                                    identity,
                                } => Box::pin(async move {
                                    runner.resume_value(context, continuation, identity).await
                                }),
                                ResidentActorBoundary::DisplayExpanded { continuation, keys } => {
                                    Box::pin(async move {
                                        runner.resume_value(context, continuation, keys).await
                                    })
                                }
                                _ => unreachable!(
                                    "display acknowledgement is independently resumable"
                                ),
                            };
                            let pending = ParkedWorkbenchEffect {
                                wait: OwnedWorkbenchWait::Prepared(
                                    commands::CommandResolution::ordinary(operation),
                                ),
                                display,
                                ..pending
                            };
                            Ok(WorkbenchAdvance::Park(behavior.resume_owned_effect_task(
                                owned,
                                kernel.clone(),
                                pending,
                            )))
                        }
                        Err(error) => {
                            let current = owned
                                .state
                                .cursor
                                .running
                                .as_mut()
                                .expect("same display fragment");
                            current.inflight_effect = None;
                            current.resume_failure = Some(error);
                            record_workbench_operation(
                                &mut owned.state.cursor.unit.operations,
                                owned.state.request.execution_id(),
                                owned.state.cursor.index,
                                pending.ordinal,
                                &pending.effect,
                                None,
                                pending.started.elapsed(),
                                WorkbenchOperationDisposition::Unknown,
                            );
                            Ok(WorkbenchAdvance::Park(Self::continue_owned_task(owned)))
                        }
                    },
                );
            }

            OwnedWorkbenchWait::Launch(prepared) => {
                let environment = self.environment.clone();
                let launch_kernel = kernel.clone();
                return Self::owned_step_task(
                    owned,
                    move |_| {
                        Box::pin(child_launch::await_launch(
                            environment,
                            launch_kernel,
                            prepared,
                        ))
                    },
                    move |behavior, kernel, owned, completed| {
                        let resume = behavior.apply_child_launch(kernel, completed);
                        let operation = Box::pin(child_launch::resume_launch(
                            behavior.environment.clone(),
                            kernel.clone(),
                            resume,
                        ));
                        let pending = ParkedWorkbenchEffect {
                            display: pending.display,
                            wait: OwnedWorkbenchWait::Prepared(
                                commands::CommandResolution::ordinary(operation),
                            ),
                            ordinal: pending.ordinal,
                            effect: pending.effect,
                            started: pending.started,
                            success_disposition: pending.success_disposition,
                        };
                        Ok(WorkbenchAdvance::Park(behavior.resume_owned_effect_task(
                            owned,
                            kernel.clone(),
                            pending,
                        )))
                    },
                );
            }
            wait => ParkedWorkbenchEffect { wait, ..pending },
        };
        if let OwnedWorkbenchWait::Command {
            request: crate::generated::commands::CommandsReq::CommandPresentWith(job, presentation),
            ..
        } = &pending.wait
        {
            let named_tool = owned.state.request.tool_call().is_some();
            let request = command_presentation::CommandPresentationRequest {
                job: job.clone(),
                presentation: presentation.clone(),
                summarize: !named_tool
                    && owned
                        .state
                        .cursor
                        .running
                        .as_ref()
                        .expect("same presentation fragment")
                        .fragment
                        .as_ref()
                        .expect("presentation retains its fragment")
                        .summarizes_bound_commands(),
                named_tool,
                display_remaining: owned
                    .state
                    .cursor
                    .unit
                    .display_budget
                    .command_allowance(named_tool),
            };
            let environment = self.environment.clone();
            let permitted = self
                .descriptor
                .capabilities()
                .effect_keys()
                .contains(&crate::ActorEffectKey::Commands);
            return OwnedWorkbenchTask::new(Box::pin(async move {
                let (timing, cleanup) = owned.scopes();
                let control = owned
                    .state
                    .effects
                    .control
                    .clone()
                    .expect("original cancellation owner");
                let model = owned.state.effects.model.clone();
                let retirement = owned.retirement.clone();
                let preparing = crate::resident_workbench::with_execution_control(
                    control.clone(),
                    timing.scope(cleanup.scope(command_presentation::prepare(
                        &environment.commands,
                        &owned.state.effects.context,
                        request,
                        permitted,
                    ))),
                );
                let prepared =
                    join_execution_step(preparing, control.clone(), retirement, model.clone())
                        .await;
                OwnedWorkbenchCompletion::advance(move |behavior: &mut Self, _kernel| {
                    let (timing, cleanup) = owned.scopes();
                    timing.sync_scope(|| {
                        cleanup.sync_scope(|| {
                            let result = prepared.and_then(|prepared| {
                                if control.cancellation_requested() {
                                    return Err(ResidentActorWorkbenchError::ActorProtocol(
                                        "command presentation cancelled before acceptance".into(),
                                    ));
                                }
                                let cursor = &mut owned.state.cursor;
                                let fragment = cursor
                                    .running
                                    .as_mut()
                                    .expect("same presentation fragment")
                                    .fragment
                                    .as_mut()
                                    .expect("presentation retains its fragment");
                                prepared.apply(
                                    &environment.commands,
                                    owned.state.effects.context.actor,
                                    fragment,
                                    cursor.unit.display_budget.command_remaining(named_tool),
                                    &mut cursor.unit.effect_output,
                                    &mut cursor.unit.recovered_bindings,
                                )
                            });
                            if let Err(error) = result {
                                owned
                                    .state
                                    .cursor
                                    .running
                                    .as_mut()
                                    .expect("same effect fragment")
                                    .inflight_effect = None;
                                record_workbench_operation(
                                    &mut owned.state.cursor.unit.operations,
                                    owned.state.request.execution_id(),
                                    owned.state.cursor.index,
                                    pending.ordinal,
                                    &pending.effect,
                                    pending.display.clone(),
                                    pending.started.elapsed(),
                                    WorkbenchOperationDisposition::Unknown,
                                );
                                owned
                                    .state
                                    .cursor
                                    .running
                                    .as_mut()
                                    .expect("same presentation fragment")
                                    .resume_failure = Some(error);
                                return Ok(WorkbenchAdvance::Park(Self::continue_owned_task(
                                    owned,
                                )));
                            }
                            // Rendering, display budget and page receipt advance together
                            // before the native continuation receives this acknowledgement.
                            Ok(WorkbenchAdvance::Park(
                                behavior.resume_owned_effect_task(owned, kernel, pending),
                            ))
                        })
                    })
                })
            }));
        }
        self.resume_owned_effect_task(owned, kernel, pending)
    }

    fn resume_owned_effect_task(
        &self,
        owned: OwnedExecution<H, O>,
        kernel: KernelContext,
        pending: ParkedWorkbenchEffect,
    ) -> OwnedWorkbenchTask<Self> {
        let environment = self.environment.clone();
        let commands_permitted = self
            .descriptor
            .capabilities()
            .effect_keys()
            .contains(&crate::ActorEffectKey::Commands);
        let context = owned.state.effects.context.clone();
        let control = owned
            .state
            .effects
            .control
            .clone()
            .unwrap_or_else(crate::WorkbenchExecutionControl::untracked);
        let invocation = owned.state.effects.invocation_work.clone();
        let model = owned.state.effects.model.clone();
        if owned
            .state
            .cursor
            .running
            .as_ref()
            .is_some_and(|current| current.execution.has_green())
        {
            let (wait, receipt) = green_notebook::EffectReceipt::split(pending);
            let control = owned
                .state
                .cursor
                .running
                .as_ref()
                .and_then(|current| current.execution.active_wait_control())
                .unwrap_or(control);
            // Each child's expiry claim is independent. Whole-cell cancellation
            // is still observed by the original owned Green task.
            control.arm_sleep();
            let operation = Box::pin(await_effect(
                environment,
                kernel,
                context,
                control,
                wait,
                commands_permitted,
                invocation,
                model,
            ));
            let mut owned = owned;
            let current = owned
                .state
                .cursor
                .running
                .as_mut()
                .expect("async original fragment");
            current.inflight_effect = None;
            current.execution.enqueue_frontier(
                std::mem::take(&mut current.scopes),
                Box::pin(async move { receipt.attach(operation.await) }),
            );
            return self.owned_green_task(owned);
        }
        let observed_child = pending.wait.observe_after_resume();
        Self::owned_step_task(
            owned,
            move |_| {
                Box::pin(await_effect(
                    environment,
                    kernel,
                    context,
                    control,
                    pending.wait,
                    commands_permitted,
                    invocation,
                    model,
                ))
            },
            move |behavior, _kernel, mut owned, mut result| {
                if let Some(supersession) = result.supersession.take() {
                    if supersession.matches(
                        owned.state.effects.context.actor,
                        owned
                            .state
                            .effects
                            .control
                            .as_ref()
                            .expect("admitted execution control"),
                    ) {
                        owned.state.effects.supersession = Some(supersession);
                    } else {
                        result.outcome = Err(ResidentActorWorkbenchError::ActorProtocol(
                            "generation supersession belongs to another execution".into(),
                        ));
                    }
                }
                owned
                    .state
                    .cursor
                    .running
                    .as_mut()
                    .expect("same effect fragment")
                    .inflight_effect = None;
                record_workbench_operation(
                    &mut owned.state.cursor.unit.operations,
                    owned.state.request.execution_id(),
                    owned.state.cursor.index,
                    pending.ordinal,
                    &pending.effect,
                    pending.display.clone(),
                    pending.started.elapsed(),
                    scoped_operation_disposition(pending.success_disposition, result.disposition),
                );
                let current = owned
                    .state
                    .cursor
                    .running
                    .as_mut()
                    .expect("same effect fragment");
                match result.outcome {
                    Ok(outcome) => {
                        if let Some(child) = observed_child {
                            behavior.record_child_observation(child);
                        }
                        current.outcome = Some(outcome);
                    }
                    Err(error) => current.resume_failure = Some(error),
                }
                Ok(WorkbenchAdvance::Park(Self::continue_owned_task(owned)))
            },
        )
    }

    fn owned_green_task(&self, owned: OwnedExecution<H, O>) -> OwnedWorkbenchTask<Self> {
        Self::owned_step_task(
            owned,
            |owned| {
                Box::pin(async move {
                    let control = owned
                        .state
                        .effects
                        .control
                        .clone()
                        .expect("original async cancellation owner");
                    let execution = &mut owned
                        .state
                        .cursor
                        .running
                        .as_mut()
                        .expect("original async fragment")
                        .execution;
                    tokio::select! {
                        biased;
                        cause = control.wait_for_cancellation() => {
                            execution.cancel_parent();
                            Err(ResidentActorWorkbenchError::InvocationCancelled(cause))
                        }
                        ready = execution.next() => ready,
                    }
                })
            },
            |behavior, kernel, mut owned, result| {
                let applied = result.and_then(|completion| {
                    behavior.apply_green_completion(&mut owned.state, completion)
                });
                match applied {
                    Ok(true) => Ok(WorkbenchAdvance::Park(Self::continue_owned_task(owned))),
                    Ok(false) => Ok(WorkbenchAdvance::Park(behavior.owned_green_task(owned))),
                    Err(error) => {
                        let failure = workbench_failure_from_active_unit(
                            &mut owned.state.cursor,
                            owned.state.request.items.len(),
                            error,
                        );
                        Self::begin_owned_finalization(behavior, kernel, owned, Err(failure))
                    }
                }
            },
        )
    }

    fn finish_owned_task(
        owned: OwnedExecution<H, O>,
        result: Result<KernelStep<WorkbenchResponse>, WorkbenchExecutionFailure>,
    ) -> OwnedWorkbenchTask<Self> {
        OwnedWorkbenchTask::new(Box::pin(async move {
            OwnedWorkbenchCompletion::advance(move |behavior: &mut Self, kernel| {
                Self::begin_owned_finalization(behavior, kernel, owned, result)
            })
        }))
    }

    fn begin_owned_finalization(
        behavior: &mut Self,
        kernel: &KernelContext,
        mut owned: OwnedExecution<H, O>,
        mut result: Result<KernelStep<WorkbenchResponse>, WorkbenchExecutionFailure>,
    ) -> Result<WorkbenchAdvance<Self>, KernelInvocationFailure> {
        if owned.state.effects.supersession.is_none() {
            owned.state.effects.supersession = owned
                .state
                .effects
                .control
                .as_ref()
                .and_then(|control| control.generation_supersession());
        }
        // Error paths bypass response rendering, but publication requires the
        // same checked item kinds as a successful response.
        let receipts = match &mut result {
            Ok(KernelStep::Continue(response) | KernelStep::ContinueLater(response))
            | Ok(KernelStep::Stop {
                output: response, ..
            }) => &mut response.items,
            Err(failure) => &mut failure.receipts,
        };
        if let Some(control) = &owned.state.effects.control {
            control.retain_generation_operations(receipts);
        }
        annotate_workbench_receipts(
            receipts,
            owned
                .state
                .cursor
                .cell_check
                .as_ref()
                .map(|checked| checked.items.as_slice()),
        );
        if owned.private.is_some() && owned.state.effects.supersession.is_some() {
            let claimed = match owned.cleanup.registration().claim_superseded_settlement(
                owned.state.effects.context.clone(),
                owned
                    .private
                    .as_ref()
                    .expect("original private scope")
                    .clone(),
                owned
                    .state
                    .effects
                    .supersession
                    .as_ref()
                    .expect("actual retirement receipt")
                    .clone(),
                owned
                    .state
                    .effects
                    .control
                    .as_ref()
                    .expect("original control")
                    .clone(),
            ) {
                Ok(claimed) => claimed,
                Err(error) => {
                    let failure = private_publication_rejection(
                        owned
                            .state
                            .effects
                            .control
                            .as_ref()
                            .expect("original control"),
                        result,
                        error,
                    );
                    return Self::settle_owned_execution(behavior, kernel, owned, Err(failure));
                }
            };
            owned.state.effects.invocation_work.close();
            return Ok(WorkbenchAdvance::Park(
                Self::settle_superseded_execution_task(
                    owned,
                    behavior.environment.clone(),
                    kernel.clone(),
                    result,
                    claimed,
                ),
            ));
        }
        if owned.private.is_some() && private_nonpublication_reason(&result).is_none() {
            if !owned.state.effects.invocation_work.begin_publication() {
                let failure = private_publication_rejection(
                    owned.state.effects.control.as_ref().unwrap(),
                    result,
                    ResidentActorWorkbenchError::ActorProtocol(
                        "invocation closed before publication began".into(),
                    ),
                );
                return Self::settle_owned_execution(behavior, kernel, owned, Err(failure));
            }
            return Ok(WorkbenchAdvance::Park(Self::publish_owned_execution_task(
                owned,
                behavior.environment.clone(),
                kernel.clone(),
                result,
            )));
        }
        owned.state.effects.invocation_work.close();
        owned
            .state
            .effects
            .control
            .as_ref()
            .expect("owned execution retains its original control")
            .publication_decision()
            .terminate();
        if owned.private.is_some() {
            let reason = if owned
                .state
                .effects
                .control
                .as_ref()
                .unwrap()
                .native_cancel()
                .load(std::sync::atomic::Ordering::Acquire)
            {
                WorkbenchNotPublishedReason::Cancelled
            } else {
                private_nonpublication_reason(&result)
                    .expect("unsuccessful admitted cell has a nonpublication reason")
            };
            set_private_publication(
                &mut result,
                WorkbenchPublicationOutcome::NotPublished { reason },
            );
        }
        Self::settle_owned_execution(behavior, kernel, owned, result)
    }

    fn settle_owned_execution(
        behavior: &mut Self,
        kernel: &KernelContext,
        owned: OwnedExecution<H, O>,
        result: Result<KernelStep<WorkbenchResponse>, WorkbenchExecutionFailure>,
    ) -> Result<WorkbenchAdvance<Self>, KernelInvocationFailure> {
        let (timing, cleanup) = owned.scopes();
        timing.sync_scope(|| {
            cleanup.sync_scope(|| {
                let finalization =
                    behavior.begin_workbench_finalization(&owned.state, kernel, result);
                Ok(WorkbenchAdvance::Park(
                    Self::settle_owned_finalization_task(
                        owned,
                        behavior.environment.clone(),
                        finalization,
                    ),
                ))
            })
        })
    }

    fn settle_superseded_execution_task(
        owned: OwnedExecution<H, O>,
        environment: ResidentEnvironment<H, O>,
        kernel: KernelContext,
        result: Result<KernelStep<WorkbenchResponse>, WorkbenchExecutionFailure>,
        claimed: crate::resident_workbench::SupersededNotebookSettlement,
    ) -> OwnedWorkbenchTask<Self> {
        let runner = environment.runner.clone();
        Self::owned_step_task(
            owned,
            move |owned| {
                Box::pin(async move {
                    // The claimed checkout aborts remaining native frames before
                    // runtime settles the original private checked execution.
                    if let Some(running) = owned.state.cursor.running.as_mut() {
                        running.execution.cancel_parent();
                    }
                    if let Some(dependencies) = owned.state.cursor.dependencies.as_mut() {
                        dependencies.retire_input_for_publication().await?;
                    }
                    runner.settle_superseded_private_execution(claimed).await
                })
            },
            move |behavior, _kernel, owned, settled| {
                owned
                    .state
                    .effects
                    .control
                    .as_ref()
                    .expect("original control")
                    .publication_decision()
                    .terminate();
                let result = match settled {
                    Ok(settled) => mark_generation_reset(result, settled),
                    Err(error) => Err(private_publication_rejection(
                        owned
                            .state
                            .effects
                            .control
                            .as_ref()
                            .expect("original control"),
                        result,
                        error,
                    )),
                };
                Self::settle_owned_execution(behavior, &kernel, owned, result)
            },
        )
    }

    fn publish_owned_execution_task(
        owned: OwnedExecution<H, O>,
        environment: ResidentEnvironment<H, O>,
        kernel: KernelContext,
        result: Result<KernelStep<WorkbenchResponse>, WorkbenchExecutionFailure>,
    ) -> OwnedWorkbenchTask<Self> {
        let runner = environment.runner.clone();
        Self::owned_step_task(
            owned,
            move |owned| {
                let private = owned
                    .private
                    .as_ref()
                    .expect("publication retains original private admission")
                    .clone();
                let context = owned.state.effects.context.clone();
                Box::pin(async move {
                    let actor = context.actor;
                    tracing::info!(target: "exomonad_actor::workbench_phase", actor = %actor, phase = "private_publish_started", "workbench phase");
                    let published = async {
                        if let Some(dependencies) = owned.state.cursor.dependencies.as_mut() {
                            dependencies.retire_input_for_publication().await?;
                        }
                        runner.publish_private_execution(context, private).await
                    }
                    .await;
                    tracing::info!(target: "exomonad_actor::workbench_phase", actor = %actor, phase = "private_publish_completed", "workbench phase");
                    published
                })
            },
            move |behavior, _kernel, owned, published| {
                use crate::resident_workbench::PrivateExecutionPublication;
                use tidepool_runtime::session::PublicManifestCommit;
                match published {
                    Ok(PrivateExecutionPublication::Manifest {
                        commit: PublicManifestCommit::Durable | PublicManifestCommit::Ephemeral,
                        native_bindings,
                        ..
                    }) => Self::settle_owned_execution(
                        behavior,
                        &kernel,
                        owned,
                        mark_private_publication(result, &native_bindings),
                    ),
                    Ok(PrivateExecutionPublication::Manifest {
                        commit: PublicManifestCommit::RecoveryRequired { error },
                        ..
                    }) => {
                        let publication = WorkbenchPublicationOutcome::RecoveryRequired {
                            detail: error.to_string(),
                        };
                        let failure = private_publication_failure(
                            result,
                            ResidentActorWorkbenchError::Resident(ResidentError::Session(*error)),
                            publication,
                        );
                        Self::settle_owned_execution(behavior, &kernel, owned, Err(failure))
                    }
                    Ok(PrivateExecutionPublication::Manifest {
                        commit: PublicManifestCommit::Cancelled,
                        ..
                    }) => {
                        if !owned
                            .state
                            .effects
                            .control
                            .as_ref()
                            .unwrap()
                            .native_cancel()
                            .load(std::sync::atomic::Ordering::Acquire)
                        {
                            let error = ResidentActorWorkbenchError::ActorProtocol(
                                "private publication refused after execution terminated".into(),
                            );
                            let failure = private_publication_rejection(
                                owned.state.effects.control.as_ref().unwrap(),
                                result,
                                error,
                            );
                            return Self::settle_owned_execution(
                                behavior,
                                &kernel,
                                owned,
                                Err(failure),
                            );
                        }
                        let mut result = result;
                        match &mut result {
                            Ok(
                                KernelStep::Continue(response)
                                | KernelStep::ContinueLater(response),
                            )
                            | Ok(KernelStep::Stop {
                                output: response, ..
                            }) => response.status = WorkbenchRunStatus::RequestCancelled,
                            Err(_) => {}
                        }
                        set_private_publication(
                            &mut result,
                            WorkbenchPublicationOutcome::NotPublished {
                                reason: WorkbenchNotPublishedReason::Cancelled,
                            },
                        );
                        Self::settle_owned_execution(behavior, &kernel, owned, result)
                    }
                    failure => {
                        let error = match failure {
                            Err(error) => error,
                            Ok(PrivateExecutionPublication::Manifest {
                                commit: PublicManifestCommit::Refused { error },
                                ..
                            }) => ResidentActorWorkbenchError::Resident(ResidentError::Session(
                                *error,
                            )),
                            Ok(PrivateExecutionPublication::Rejected { reason, diagnostic }) => {
                                ResidentActorWorkbenchError::ActorProtocol(format!(
                                    "private publication rejected: {reason:?}: {diagnostic}"
                                ))
                            }
                            Ok(PrivateExecutionPublication::Manifest { commit, .. }) => {
                                ResidentActorWorkbenchError::ActorProtocol(format!(
                                    "private publication did not commit: {commit:?}"
                                ))
                            }
                        };
                        let failure = private_publication_rejection(
                            owned
                                .state
                                .effects
                                .control
                                .as_ref()
                                .expect("owned execution retains its original control"),
                            result,
                            error,
                        );
                        Self::settle_owned_execution(behavior, &kernel, owned, Err(failure))
                    }
                }
            },
        )
    }

    fn settle_owned_finalization_task(
        owned: OwnedExecution<H, O>,
        environment: ResidentEnvironment<H, O>,
        finalization: WorkbenchFinalization,
    ) -> OwnedWorkbenchTask<Self> {
        Self::owned_step_task(
            owned,
            move |owned| {
                Box::pin(async move {
                    let mut result =
                        settle_execution_finalization(owned, environment.clone(), finalization)
                            .await;
                    if owned.state.effects.initial_context {
                        if let Err(error) = Self::retain_initial_context_execution(
                            owned
                                .state
                                .effects
                                .lifecycle
                                .as_ref()
                                .expect("admitted initial context retains its owner"),
                            owned.state.effects.context.actor,
                            owned
                                .state
                                .request
                                .execution_id()
                                .expect("initial context has an issued operation"),
                            &result.result,
                        )
                        .await
                        {
                            result = retain_cleanup_failure(
                                owned.state.effects.context.actor,
                                format!(
                                    "initial context result retention remains uncertain: {error}"
                                ),
                                result,
                            );
                        }
                    }
                    result
                })
            },
            |behavior, _kernel, mut owned, result| {
                let (result, notifications) =
                    behavior.complete_workbench_finalization(&mut owned.state, result);
                if !notifications.is_empty()
                    || behavior.environment.requests.has_pending_model_notices()
                {
                    // Attention transfer has separate registry/inbox custody;
                    // channel backpressure cannot retain an invocation's settlement.
                    drop(publish_request_notifications(
                        &behavior.environment.requests,
                        &behavior.environment.deployments,
                    ));
                }
                Self::complete_owned_finalization(owned, result)
            },
        )
    }

    fn complete_owned_finalization(
        mut owned: OwnedExecution<H, O>,
        result: Result<KernelStep<WorkbenchResponse>, KernelInvocationFailure>,
    ) -> Result<WorkbenchAdvance<Self>, KernelInvocationFailure> {
        if owned
            .state
            .effects
            .invocation_work
            .cleanup_observation()
            .is_some_and(|cleanup| cleanup.uncertainty().is_none())
        {
            owned.cleanup.disarm_if_native_confirmed();
        }
        let outcome = match &result {
            Ok(
                KernelStep::Continue(response)
                | KernelStep::ContinueLater(response)
                | KernelStep::Stop {
                    output: response, ..
                },
            ) => format!("{:?}", response.status),
            Err(_) => "error".into(),
        };
        owned
            .timing
            .take()
            .expect("one terminal timing owner")
            .finish(&outcome);
        // Exact resources and continuation custody cross the last fence.
        let _owned = owned;
        result.map(WorkbenchAdvance::Complete)
    }
}

fn mark_generation_reset(
    mut result: Result<KernelStep<WorkbenchResponse>, WorkbenchExecutionFailure>,
    settled: tidepool_runtime::session::SupersededPrivateExecution,
) -> Result<KernelStep<WorkbenchResponse>, WorkbenchExecutionFailure> {
    use tidepool_runtime::session::SupersededPrivateExecution;
    let (writes, retirement) = match settled {
        SupersededPrivateExecution::Empty { retirement } => (None, retirement),
        SupersededPrivateExecution::Discarded { writes, retirement } => (Some(writes), retirement),
    };
    // The runtime method has completed synchronous private-scope retirement.
    // These counts describe released roots, not outstanding external leases;
    // ordinary execution finalization still settles the latter's owners.
    tracing::info!(target: "exomonad_actor::workbench_phase",
        scopes_retired = retirement.scopes_retired,
        bindings_retired = retirement.bindings_retired,
        roots_released = retirement.roots_released,
        "superseded private execution retired");
    let response = match &mut result {
        Ok(KernelStep::Continue(response) | KernelStep::ContinueLater(response))
        | Ok(KernelStep::Stop {
            output: response, ..
        }) => response,
        Err(failure) => {
            failure.publication = Some(match writes {
                Some(writes) => WorkbenchPublicationOutcome::Rejected {
                    detail: format!(
                        "reload committed; the original generation was retired; private writes {writes:?} were discarded after the continuation failed"
                    ),
                },
                None => WorkbenchPublicationOutcome::NotPublished {
                    reason: WorkbenchNotPublishedReason::GenerationReset,
                },
            });
            return result;
        }
    };
    if writes.is_some() || response.next_index < response.total {
        response.status = WorkbenchRunStatus::Rejected;
        response.publication = Some(WorkbenchPublicationOutcome::Rejected {
            detail: format!(
                "reload committed; the original generation was retired; private writes {:?} were discarded and {} trailing input units were not run",
                writes,
                response.total.saturating_sub(response.next_index)
            ),
        });
    } else {
        response.publication = Some(WorkbenchPublicationOutcome::NotPublished {
            reason: WorkbenchNotPublishedReason::GenerationReset,
        });
    }
    result
}

fn private_nonpublication_reason(
    result: &Result<KernelStep<WorkbenchResponse>, WorkbenchExecutionFailure>,
) -> Option<WorkbenchNotPublishedReason> {
    let response = match result {
        Ok(KernelStep::Continue(response) | KernelStep::ContinueLater(response))
        | Ok(KernelStep::Stop {
            output: response, ..
        }) => response,
        Err(_) => return Some(WorkbenchNotPublishedReason::Failed),
    };
    match response.status {
        WorkbenchRunStatus::Rejected => Some(WorkbenchNotPublishedReason::Rejected),
        WorkbenchRunStatus::RequestCancelled => Some(WorkbenchNotPublishedReason::Cancelled),
        WorkbenchRunStatus::Committed | WorkbenchRunStatus::Completed
            if response.next_index == response.total =>
        {
            None
        }
        WorkbenchRunStatus::Replied | WorkbenchRunStatus::Backgrounded => None,
        _ => Some(WorkbenchNotPublishedReason::Failed),
    }
}

fn set_private_publication(
    result: &mut Result<KernelStep<WorkbenchResponse>, WorkbenchExecutionFailure>,
    publication: WorkbenchPublicationOutcome,
) {
    match result {
        Ok(KernelStep::Continue(response) | KernelStep::ContinueLater(response))
        | Ok(KernelStep::Stop {
            output: response, ..
        }) => response.publication = Some(publication),
        Err(failure) => failure.publication = Some(publication),
    }
}

fn private_publication_bindings(
    result: &Result<KernelStep<WorkbenchResponse>, WorkbenchExecutionFailure>,
    native_bindings: &[String],
) -> Vec<String> {
    let receipts = match result {
        Ok(KernelStep::Continue(response) | KernelStep::ContinueLater(response))
        | Ok(KernelStep::Stop {
            output: response, ..
        }) => &response.items,
        Err(failure) => &failure.receipts,
    };
    receipts
        .iter()
        .flat_map(|receipt| receipt.installed_bindings.iter().cloned())
        .chain(native_bindings.iter().cloned())
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect()
}

fn mark_private_publication(
    mut result: Result<KernelStep<WorkbenchResponse>, WorkbenchExecutionFailure>,
    native_bindings: &[String],
) -> Result<KernelStep<WorkbenchResponse>, WorkbenchExecutionFailure> {
    let bindings = private_publication_bindings(&result, native_bindings);
    let publication = WorkbenchPublicationOutcome::Published { bindings };
    set_private_publication(&mut result, publication);
    result
}

fn private_publication_rejection(
    control: &crate::WorkbenchExecutionControl,
    result: Result<KernelStep<WorkbenchResponse>, WorkbenchExecutionFailure>,
    source: ResidentActorWorkbenchError,
) -> WorkbenchExecutionFailure {
    // A run fence remains a recovery requirement even if cancellation also
    // wins this invocation. Retain the exact failure and completed receipts.
    control.publication_decision().terminate();
    let publication = if source.failure_facts().requires_recovery {
        WorkbenchPublicationOutcome::RecoveryRequired {
            detail: source.to_string(),
        }
    } else if control
        .native_cancel()
        .load(std::sync::atomic::Ordering::Acquire)
    {
        WorkbenchPublicationOutcome::NotPublished {
            reason: WorkbenchNotPublishedReason::Cancelled,
        }
    } else {
        WorkbenchPublicationOutcome::Rejected {
            detail: source.to_string(),
        }
    };
    private_publication_failure(result, source, publication)
}

fn private_publication_failure(
    result: Result<KernelStep<WorkbenchResponse>, WorkbenchExecutionFailure>,
    source: ResidentActorWorkbenchError,
    publication: WorkbenchPublicationOutcome,
) -> WorkbenchExecutionFailure {
    match result {
        Ok(KernelStep::Continue(response) | KernelStep::ContinueLater(response))
        | Ok(KernelStep::Stop {
            output: response, ..
        }) => WorkbenchExecutionFailure {
            receipts: response.items,
            point: WorkbenchFailurePoint::Publication {
                completed_input_units: response.next_index,
            },
            publication: Some(publication),
            total: response.total,
            source,
        },
        Err(failure) => WorkbenchExecutionFailure {
            source: ResidentActorWorkbenchError::FinalizationAfterFailure {
                primary: Box::new(failure.source),
                secondary: Box::new(source),
            },
            publication: Some(publication),
            ..failure
        },
    }
}

// These refusals precede native journal enrollment. Their issued provider
// control must acknowledge that no native finalizer or cleanup owner will run.
fn not_admitted_task<B: 'static>(
    control: Option<&crate::WorkbenchExecutionControl>,
    error: KernelInvocationFailure,
) -> WorkbenchDispatch<B> {
    let reply = match control {
        Some(control) => control.settle_not_admitted(Err(error)),
        None => Err(error),
    };
    terminal_task(reply.map(KernelStep::Continue))
}

fn terminal_task<B: 'static>(
    result: Result<KernelStep<WorkbenchResponse>, KernelInvocationFailure>,
) -> WorkbenchDispatch<B> {
    WorkbenchDispatch::Owned(OwnedWorkbenchTask::new(Box::pin(async move {
        OwnedWorkbenchCompletion::new(move |_| result)
    })))
}

pub(super) async fn await_effect<H, O>(
    environment: ResidentEnvironment<H, O>,
    kernel: KernelContext,
    context: ActorSessionContext,
    control: Arc<crate::WorkbenchExecutionControl>,
    wait: OwnedWorkbenchWait,
    commands_permitted: bool,
    invocation: Arc<InvocationWork>,
    model: Option<Arc<dyn crate::CellModelBinding>>,
) -> commands::CommandResolution
where
    H: DispatchEffect<O> + Send + 'static,
    O: OutputSink + Sync + 'static,
{
    let result = match wait {
        OwnedWorkbenchWait::Launch(_) | OwnedWorkbenchWait::Display { .. } => {
            unreachable!("child launch requires fenced actor application")
        }
        OwnedWorkbenchWait::Prepared(operation) => return operation.await,
        OwnedWorkbenchWait::Drain {
            continuation,
            target,
        } => {
            return drain_wait::await_drain(
                environment,
                kernel,
                context,
                control,
                continuation,
                target,
            )
            .await;
        }
        OwnedWorkbenchWait::Exit {
            continuation,
            terminal,
            ..
        } => {
            terminal_wait::await_exit(
                environment,
                kernel,
                context,
                control,
                continuation,
                terminal,
            )
            .await
        }
        OwnedWorkbenchWait::PollExit {
            continuation,
            terminal,
            ..
        } => {
            environment
                .runner
                .resume_optional_terminal(context, continuation, terminal)
                .await
        }
        OwnedWorkbenchWait::Watch(poll) => {
            request_wait::await_watch(environment, kernel, context, control, poll).await
        }
        OwnedWorkbenchWait::Sleep {
            continuation,
            duration,
        } => {
            clock_wait::await_sleep(
                environment,
                kernel,
                context,
                control,
                continuation,
                duration,
            )
            .await
        }
        OwnedWorkbenchWait::External { continuation, work } => {
            await_external(
                environment,
                kernel,
                context,
                Some(control),
                continuation,
                work,
                model,
            )
            .await
        }
        OwnedWorkbenchWait::Jev {
            continuation,
            request,
        } => {
            ask_jev(
                environment,
                kernel,
                context,
                Some(control),
                continuation,
                request,
            )
            .await
        }
        OwnedWorkbenchWait::Command {
            continuation,
            request,
        } => {
            let exec_started = std::time::Instant::now();
            let wait_control = (commands_permitted && commands::waits_for_completion(&request))
                .then_some(control.as_ref());
            let result = commands::resolve_command(
                &environment,
                &kernel,
                &context,
                continuation,
                request,
                commands_permitted,
                wait_control,
                Some(invocation.as_ref()),
            )
            .await;
            crate::call_timing::add_exec_ms(exec_started.elapsed().as_millis());
            return result;
        }
    };
    commands::CommandResolution::from_outcome(result)
}

pub(super) async fn await_external<H, O>(
    environment: ResidentEnvironment<H, O>,
    kernel: KernelContext,
    context: ActorSessionContext,
    control: Option<Arc<crate::WorkbenchExecutionControl>>,
    continuation: ResidentHole,
    work: tidepool_effect::DeferredEffect,
    model: Option<Arc<dyn crate::CellModelBinding>>,
) -> Result<ResidentOutcome, ResidentActorWorkbenchError>
where
    H: DispatchEffect<O> + Send + 'static,
    O: OutputSink + Sync + 'static,
{
    let cancellation = work.cancellation_signal();
    let running = environment
        .runner
        .run_external(context.clone(), continuation, work);
    tokio::pin!(running);
    tokio::select! {
        outcome = &mut running => outcome,
        _ = async {
            match &control {
                Some(control) => control.wait_for_cancellation().await,
                None => std::future::pending().await,
            }
        } => {
            if let Some(model) = &model { model.cancel(); }
            if let Some(cancellation) = cancellation { cancellation.request(); }
            // Cancellation requests do not prove owner settlement.
            running.await
        }
        _ = kernel.wait_requested_shutdown() => {
            if let Some(model) = &model { model.cancel(); }
            if let Some(control) = &control { control.request_cancellation(); }
            if let Some(cancellation) = cancellation { cancellation.request(); }
            running.await
        }
    }
}

pub(super) async fn ask_jev<H, O>(
    environment: ResidentEnvironment<H, O>,
    kernel: KernelContext,
    context: ActorSessionContext,
    control: Option<Arc<crate::WorkbenchExecutionControl>>,
    continuation: ResidentHole,
    request: String,
) -> Result<ResidentOutcome, ResidentActorWorkbenchError>
where
    H: DispatchEffect<O> + Send + 'static,
    O: OutputSink + Sync + 'static,
{
    let backend = Arc::clone(&environment.jev);
    // The packet is opaque JSON from here: `Jev.Operators` on the
    // Haskell side already carries the questions, labels and
    // (on the way back) likelihoods. Full bodies are debug-only
    // and bounded; `info` stays one compact line either way.
    tracing::debug!(
        actor = %context.actor,
        packet = %crate::workbench_display::bounded_output(&request, 4096),
        "jev call packet"
    );
    let started = std::time::Instant::now();
    let asking = backend.ask(request);
    tokio::pin!(asking);
    let answer = tokio::select! {
        answer = &mut asking => answer,
        _ = kernel.wait_requested_shutdown() => {
            if let Some(control) = &control { control.request_cancellation(); }
            asking.await
        }
        _ = async {
            match &control {
                Some(control) => control.wait_for_cancellation().await,
                None => std::future::pending().await,
            }
        } => asking.await,
    };
    let elapsed_ms = started.elapsed().as_millis();
    crate::call_timing::add_jev_ms(elapsed_ms);
    match &answer {
        Ok(body) => {
            tracing::debug!(
                actor = %context.actor,
                answer = %crate::workbench_display::bounded_output(body, 4096),
                "jev call answer"
            );
            tracing::info!(actor = %context.actor, elapsed_ms, "jev call answered");
        }
        Err(failure) => {
            tracing::info!(
                actor = %context.actor,
                ?failure,
                elapsed_ms,
                "jev call failed"
            );
        }
    }
    environment
        .runner
        .resume_value(context.clone(), continuation, answer)
        .await
}

#[cfg(test)]
mod authority_tests {
    use super::WorkbenchCompilationAuthority;
    use std::{path::PathBuf, sync::Arc};

    struct SourceOwner {
        identities: Vec<String>,
        roots: Vec<PathBuf>,
    }

    impl crate::RetainedSourceLayer for SourceOwner {
        fn identities(&self) -> &[String] {
            &self.identities
        }

        fn include_paths(&self) -> &[PathBuf] {
            &self.roots
        }
    }

    struct SourceService(crate::SourceLayerIssuer);

    impl crate::SourceInspection for SourceService {}

    impl crate::ActorSourceLayers for SourceService {
        fn inspection_services(self: std::sync::Arc<Self>) -> crate::SourceInspectionServices {
            crate::SourceInspectionServices::new(self)
        }
        fn stage_reload(
            self: Arc<Self>,
            _: tidepool_repr::PrincipalId,
            _: &crate::CheckpointSourceLayer,
            _: &[String],
        ) -> Result<Box<dyn crate::StagedActorSourceReload>, crate::SourceLayerReload> {
            Err(crate::SourceLayerReload::Unavailable(
                "this source fixture installs no agent spec".into(),
            ))
        }

        fn validate_source_authority(
            &self,
            source: &crate::CheckpointSourceLayer,
        ) -> Result<(), String> {
            self.0
                .owns(source)
                .then_some(())
                .ok_or_else(|| "foreign source issuer".into())
        }

        fn layer_include_for(&self, _: &str) -> Result<Vec<PathBuf>, String> {
            Ok(Vec::new())
        }

        fn bind_for(&self, _: tidepool_repr::PrincipalId, _: &str) {}
    }

    fn context() -> crate::ActorSessionContext {
        {
            let context_actor = crate::ActorRef::first(crate::ActorId(8));
            let context_placement = crate::ActorPlacement {
                session: tidepool_repr::SessionId(1),
                resource_scope: tidepool_codegen::suspension::RealmId(0),
                lexical_scope: tidepool_codegen::scope::ScopeId::ROOT,
            };
            crate::ActorSessionContext {
                actor: context_actor,
                placement: context_placement,
                effect_policy: Default::default(),
                live_payload: Default::default(),
                source_imports: Default::default(),
                haskell_effects_alias: String::new().into(),
                current_model: None,
                source_layer: vec![PathBuf::from("original-root")].into(),
                ..crate::ActorDescriptor::new("fixture", context_placement)
                    .admit_independent_world()
                    .session_context(context_actor)
            }
        }
    }

    #[test]
    fn effect_profile_is_part_of_exact_compilation_authority() {
        let source = crate::CheckpointSourceLayer::default();
        let mut async_context = context();
        async_context.haskell_effects_alias = "'[Replies]".into();
        async_context.source_layer = Vec::new().into();
        let mut sync_context = async_context.clone();
        sync_context.haskell_effects_alias = "'[ContextReadWrite, Replies]".into();
        let (_, asynchronous) =
            WorkbenchCompilationAuthority::admit(async_context, source.clone(), None, None)
                .unwrap();
        let (_, synchronous) =
            WorkbenchCompilationAuthority::admit(sync_context, source, None, None).unwrap();
        assert_ne!(
            asynchronous.authority_digest(),
            synchronous.authority_digest()
        );
    }

    #[test]
    fn effect_type_imports_are_part_of_exact_compilation_authority() {
        let source = crate::CheckpointSourceLayer::default();
        let mut original = context();
        original.source_layer = Vec::new().into();
        let digests = [
            None,
            Some("qualified Tidepool.Agent.Reply as Reply"),
            Some("qualified Tidepool.Agent.Reply.Internal as Reply"),
        ]
        .map(|import| {
            let mut context = original.clone();
            context.haskell_effects_alias = tidepool_runtime::session::HaskellTypeSource::new(
                "'[Reply.Replies]",
                tidepool_runtime::session::SourceImports::from_specs(import),
            );
            WorkbenchCompilationAuthority::admit(context, source.clone(), None, None)
                .unwrap()
                .1
                .authority_digest()
        });
        assert_ne!(digests[0], digests[1]);
        assert_ne!(digests[0], digests[2]);
        assert_ne!(digests[1], digests[2]);
    }

    #[test]
    fn admitted_authority_keeps_exact_source_owner_until_last_release() {
        let issuer = crate::SourceLayerIssuer::default();
        let owner = Arc::new(SourceOwner {
            identities: vec!["exact-revision".into()],
            roots: vec!["captured-root".into()],
        });
        let weak = Arc::downgrade(&owner);
        let source = issuer.issue(owner.clone());
        let tool = crate::InstalledToolLease::new(context().actor, source.clone(), None);
        let layers: crate::ActorSourceLayerResolver = Arc::new(SourceService(issuer));
        let (selected, authority) = WorkbenchCompilationAuthority::admit(
            context(),
            source.clone(),
            Some(tool),
            Some(&layers),
        )
        .unwrap_or_else(|error| panic!("admit owned source: {error:?}"));
        assert_eq!(selected.source_layer.as_ref(), source.include_paths());
        assert_eq!(authority.source(), &source);
        assert_eq!(authority.installed_tools().unwrap().source(), &source);
        assert_ne!(authority.authority_digest(), [0; 32]);
        drop(owner);
        drop(source);
        drop(layers);
        assert!(weak.upgrade().is_some());
        drop(authority);
        assert!(weak.upgrade().is_none());
    }

    #[test]
    fn operator_child_retains_the_installed_bootstrap_capsule_and_scope() {
        use crate::resident_workbench::generation_admission::GenerationAdmissionError;
        let mut machine = tidepool_runtime::session::ResidentSession::unbootstrapped(
            frunk::HNil,
            tidepool_mcp::CapturedOutput::new(),
            1024,
            None,
        );
        let actor = crate::ActorRef::first(crate::ActorId(8));
        let placement = crate::ActorPlacement {
            session: tidepool_repr::SessionId(1),
            resource_scope: tidepool_codegen::suspension::RealmId::fresh(),
            lexical_scope: machine.mint_isolated_scope(),
        };
        let operator = crate::ActorDescriptor::new("operator", placement)
            .admit_independent_world()
            .session_context(actor);
        operator
            .source_dependency()
            .adopt_final_scope(&mut machine, placement.lexical_scope)
            .unwrap();
        let original_scope = operator.source_dependency().source_lease().unwrap();
        let issuer = crate::SourceLayerIssuer::default();
        let owner = Arc::new(SourceOwner {
            identities: vec!["operator".into()],
            roots: Vec::new(),
        });
        let retained = Arc::downgrade(&owner);
        let capsule = issuer.issue(owner);
        let layers: crate::ActorSourceLayerResolver = Arc::new(SourceService(issuer));
        let installation = crate::InstalledToolLease::new(actor, capsule.clone(), None)
            .with_source_dependency(operator.source_dependency());
        let other = crate::ActorDescriptor::new("different bootstrap", placement)
            .admit_independent_world()
            .session_context(actor);
        other
            .source_dependency()
            .adopt_final_scope(&mut machine, placement.lexical_scope)
            .unwrap();
        use crate::resident_workbench::{
            ActorRequestSnapshot, BootstrapExpectation, InstalledToolsState,
        };
        let tools = InstalledToolsState::default();
        tools
            .install_bootstrap(BootstrapExpectation::Empty, installation)
            .unwrap();
        let snapshot = tools.snapshot_for_call().unwrap();
        let callback = ActorRequestSnapshot::SourceCallback(
            crate::InstalledToolLease::source_callback_custody(
                actor,
                capsule.clone(),
                operator.source_dependency().clone(),
            ),
        );
        assert!(matches!(
            operator.claim_child_source(),
            Err(GenerationAdmissionError::BootstrapUnavailable)
        ));
        for (context, issued) in [(other, snapshot.clone()), (operator.clone(), callback)] {
            let (selected, _) =
                WorkbenchCompilationAuthority::admit_request(context, &issued, Some(&layers))
                    .unwrap();
            assert!(matches!(
                selected.claim_child_source(),
                Err(GenerationAdmissionError::BootstrapUnavailable)
            ));
        }
        let (selected, authority) =
            WorkbenchCompilationAuthority::admit_request(operator, &snapshot, Some(&layers))
                .unwrap();
        let callback = crate::request::sources::CallbackExecution::capture(
            selected.clone(),
            Some(snapshot.clone()),
            Some(original_scope.clone()),
        );
        assert!(matches!(
            callback.context().claim_child_source(),
            Err(GenerationAdmissionError::BootstrapUnavailable)
        ));
        let recipient = crate::ActorDescriptor::new("callback recipient", placement)
            .admit_independent_world()
            .session_context(crate::ActorRef::first(crate::ActorId(10)));
        for destination in [selected.clone(), recipient] {
            let relocated = callback.relocated(destination);
            relocated.admit_activation().unwrap();
            let activated = relocated.activation_context();
            assert!(Arc::ptr_eq(
                &original_scope,
                &activated.source_dependency().source_lease().unwrap()
            ));
            assert!(matches!(
                activated.claim_child_source(),
                Err(GenerationAdmissionError::BootstrapUnavailable)
            ));
        }
        drop(callback);
        drop((capsule, tools, snapshot));
        let (claim, prerequisite) = selected.claim_child_source().unwrap();
        let child_placement = crate::ActorPlacement {
            lexical_scope: machine.mint_isolated_scope(),
            resource_scope: tidepool_codegen::suspension::RealmId::fresh(),
            ..placement
        };
        let child = crate::ActorDescriptor::new("record", child_placement)
            .admit_dependent_world(prerequisite)
            .session_context(crate::ActorRef::first(crate::ActorId(9)));
        child
            .source_dependency()
            .adopt_final_scope(&mut machine, child_placement.lexical_scope)
            .unwrap();
        drop((claim, selected, authority));
        assert!(retained.upgrade().is_some());
        let (_, nested) = child.claim_child_source().unwrap();
        let fence = original_scope.source_admission().fence().unwrap();
        assert!(
            matches!(nested.runtime_lease().admit_source(), Err(GenerationAdmissionError::Closed { scope, .. }) if scope == placement.lexical_scope)
        );
        drop((fence, nested, child));
        assert!(retained.upgrade().is_none());
    }

    #[test]
    fn authority_refuses_foreign_issuer_even_with_identical_source_observations() {
        let owner = Arc::new(SourceOwner {
            identities: vec!["same-revision".into()],
            roots: vec!["same-root".into()],
        });
        let foreign = crate::SourceLayerIssuer::default().issue(owner);
        let layers: crate::ActorSourceLayerResolver =
            Arc::new(SourceService(crate::SourceLayerIssuer::default()));
        assert!(
            WorkbenchCompilationAuthority::admit(context(), foreign, None, Some(&layers),).is_err()
        );
    }

    #[test]
    fn authority_refuses_unowned_roots_and_foreign_tool_incarnation() {
        assert!(
            WorkbenchCompilationAuthority::admit(context(), Default::default(), None, None,)
                .is_err()
        );
        let mut empty = context();
        empty.source_layer = Vec::new().into();
        let tool = crate::InstalledToolLease::new(
            crate::ActorRef::first(crate::ActorId(9)),
            Default::default(),
            None,
        );
        assert!(
            WorkbenchCompilationAuthority::admit(empty, Default::default(), Some(tool), None,)
                .is_err()
        );
    }
}
