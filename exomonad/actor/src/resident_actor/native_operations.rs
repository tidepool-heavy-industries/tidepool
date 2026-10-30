//! Construct native operations before they enter the invocation's polling adapter.
//! Adapter factories own the allocation previously made by `InvocationExecution::drive`.
//! Workbench status, cell preparation, and reply staging also have separate boxes
//! so their concrete futures are not retained in the cell executor's future.
//! No operation is polled, spawned, or transferred to another scheduler here.
use super::*;
use futures_util::future::BoxFuture;

#[inline(never)]
pub(super) fn resume_tool_invocation<'a, H, O>(
    environment: &'a ResidentEnvironment<H, O>,
    context: ActorSessionContext,
    hole: ResidentHole,
    name: String,
    arguments: serde_json::Value,
) -> BoxFuture<'a, Result<ResidentOutcome, ResidentActorWorkbenchError>>
where
    H: DispatchEffect<O> + Send + 'static,
    O: OutputSink + Sync + 'static,
{
    Box::pin(
        environment
            .runner
            .resume_tool_invocation(context, hole, name, arguments),
    )
}

#[inline(never)]
pub(super) fn capture_boundary<'a, H, O>(
    environment: &'a ResidentEnvironment<H, O>,
    context: ActorSessionContext,
    outcome: ResidentOutcome,
    realm: RealmId,
) -> BoxFuture<'a, Result<ResidentActorBoundary, ResidentActorWorkbenchError>>
where
    H: DispatchEffect<O> + Send + 'static,
    O: OutputSink + Sync + 'static,
{
    let runner = environment.boundary_runner();
    Box::pin(async move { runner.capture_boundary(context, outcome, realm).await })
}

#[inline(never)]
pub(super) fn resume_unit<'a, H, O>(
    environment: &'a ResidentEnvironment<H, O>,
    context: ActorSessionContext,
    hole: ResidentHole,
) -> BoxFuture<'a, Result<ResidentOutcome, ResidentActorWorkbenchError>>
where
    H: DispatchEffect<O> + Send + 'static,
    O: OutputSink + Sync + 'static,
{
    Box::pin(environment.runner.resume_unit(context, hole))
}

#[inline(never)]
pub(super) fn resume_reply_rejection<'a, H, O>(
    environment: &'a ResidentEnvironment<H, O>,
    context: ActorSessionContext,
    hole: ResidentHole,
    error: crate::ReplyError,
) -> BoxFuture<'a, Result<ResidentOutcome, ResidentActorWorkbenchError>>
where
    H: DispatchEffect<O> + Send + 'static,
    O: OutputSink + Sync + 'static,
{
    Box::pin(
        environment
            .runner
            .resume_reply_rejection(context, hole, error),
    )
}

#[inline(never)]
pub(super) fn resolve_command<'a, H, O>(
    behavior: &'a mut ResidentKernelBehavior<H, O>,
    kernel: &'a KernelContext,
    context: &'a ActorSessionContext,
    hole: ResidentHole,
    request: crate::generated::commands::CommandsReq,
    work: Option<&'a InvocationWork>,
) -> BoxFuture<'a, commands::CommandResolution>
where
    H: DispatchEffect<O> + Send + 'static,
    O: OutputSink + Sync + 'static,
{
    Box::pin(behavior.resolve_command(kernel, context, hole, request, work))
}

#[inline(never)]
pub(super) fn prepare_command_presentation<'a, H, O>(
    environment: &'a ResidentEnvironment<H, O>,
    context: &'a ActorSessionContext,
    request: command_presentation::CommandPresentationRequest,
    permitted: bool,
) -> BoxFuture<
    'a,
    Result<command_presentation::PreparedCommandPresentation, ResidentActorWorkbenchError>,
>
where
    H: DispatchEffect<O> + Send + 'static,
    O: OutputSink + Sync + 'static,
{
    Box::pin(command_presentation::prepare(
        &environment.commands,
        context,
        request,
        permitted,
    ))
}

#[inline(never)]
pub(super) fn resume_value<'a, H, O, T>(
    environment: &'a ResidentEnvironment<H, O>,
    context: ActorSessionContext,
    hole: ResidentHole,
    value: T,
) -> BoxFuture<'a, Result<ResidentOutcome, ResidentActorWorkbenchError>>
where
    H: DispatchEffect<O> + Send + 'static,
    O: OutputSink + Sync + 'static,
    T: tidepool_bridge::ToHaskell + Send + 'static,
{
    Box::pin(environment.runner.resume_value(context, hole, value))
}

#[inline(never)]
pub(super) fn run_scope_callback<'a, H, O>(
    environment: &'a ResidentEnvironment<H, O>,
    context: ActorSessionContext,
    callback: RootCustody,
    realm: RealmId,
    token: i64,
    work: Arc<InvocationWork>,
) -> BoxFuture<'a, Result<ResidentOutcome, ResidentActorWorkbenchError>>
where
    H: DispatchEffect<O> + Send + 'static,
    O: OutputSink + Sync + 'static,
{
    Box::pin(
        environment
            .runner
            .run_owned_scope_callback(context, callback, realm, token, work),
    )
}

#[inline(never)]
pub(super) fn advance_fragment<'a, H, O>(
    environment: &'a ResidentEnvironment<H, O>,
    context: ActorSessionContext,
    workbench: &'a crate::ResidentActorWorkbench<H, O>,
    request: owned_workbench::WorkbenchFragmentRequest,
) -> BoxFuture<'a, Result<owned_workbench::WorkbenchFragmentAdvance, ResidentActorWorkbenchError>>
where
    H: DispatchEffect<O> + Send + 'static,
    O: OutputSink + Sync + 'static,
{
    let runner = environment.boundary_runner();
    Box::pin(async move {
        owned_workbench::advance_fragment(workbench, &runner, context, request).await
    })
}

#[inline(never)]
pub(super) fn prepare_display<'a, H, O>(
    environment: &'a ResidentEnvironment<H, O>,
    context: &'a ActorSessionContext,
    execution: crate::request::sources::CallbackExecution,
    boundary: ResidentActorBoundary,
    allowance: i64,
    operation: Option<WorkbenchOperationId>,
    receipt: Option<DisplayReceiptSubmission<'a>>,
) -> BoxFuture<
    'a,
    Result<(ResidentActorBoundary, Option<WorkbenchDisplayOutput>), ResidentActorWorkbenchError>,
>
where
    H: DispatchEffect<O> + Send + 'static,
    O: OutputSink + Sync + 'static,
{
    Box::pin(prepare_actor_display_boundary(
        environment,
        context,
        execution,
        boundary,
        allowance,
        operation,
        receipt,
    ))
}

#[inline(never)]
pub(super) fn resolve_effect<'a, H, O>(
    behavior: &'a mut ResidentKernelBehavior<H, O>,
    kernel: &'a KernelContext,
    context: &'a ActorSessionContext,
    owner: CurrentEffectOwner<'a>,
    ancestry: &'a crate::CallAncestry,
    boundary: ResidentActorBoundary,
) -> BoxFuture<'a, commands::CommandResolution>
where
    H: DispatchEffect<O> + Send + 'static,
    O: OutputSink + Sync + 'static,
{
    Box::pin(behavior.resolve_effect_resolution(kernel, context, owner, ancestry, boundary))
}

#[inline(never)]
pub(super) fn prepare_cell<'a, H, O>(
    workbench: &'a crate::ResidentActorWorkbench<H, O>,
    context: ActorSessionContext,
    source: String,
) -> BoxFuture<
    'a,
    Result<(tidepool_runtime::session::CellCheck, PreparedCell), ResidentActorWorkbenchError>,
>
where
    H: DispatchEffect<O> + Send + 'static,
    O: OutputSink + Sync + 'static,
{
    Box::pin(workbench.prepare_cell(context, source))
}

#[inline(never)]
pub(super) fn resume_tool_presentation<H, O>(
    runner: ResidentActorRunner<H, O>,
    context: ActorSessionContext,
    continuation: ResidentHole,
) -> BoxFuture<'static, Result<ResidentOutcome, ResidentActorWorkbenchError>>
where
    H: DispatchEffect<O> + Send + 'static,
    O: OutputSink + Sync + 'static,
{
    Box::pin(async move { runner.resume_tool_presentation(context, continuation).await })
}

#[inline(never)]
pub(super) fn resume_scope_rejection<H, O>(
    runner: ResidentActorRunner<H, O>,
    context: ActorSessionContext,
    continuation: ResidentHole,
    detail: String,
) -> BoxFuture<'static, Result<ResidentOutcome, ResidentActorWorkbenchError>>
where
    H: DispatchEffect<O> + Send + 'static,
    O: OutputSink + Sync + 'static,
{
    Box::pin(async move {
        runner
            .resume_value(
                context,
                continuation,
                (
                    Err::<(), _>(tidepool_bridge_effects::ScopeFailure::ScopeRejected(detail)),
                    Ok::<(), tidepool_bridge_effects::CleanupError>(()),
                ),
            )
            .await
    })
}

impl<H, O> ResidentKernelBehavior<H, O>
where
    H: DispatchEffect<O> + Send + 'static,
    O: OutputSink + Sync + 'static,
{
    #[inline(never)]
    pub(super) fn workbench_status<'a>(
        &'a mut self,
        kernel: &'a KernelContext,
        context: &'a ActorSessionContext,
        workbench: &'a crate::ResidentActorWorkbench<H, O>,
        issued_snapshot: Option<&'a crate::resident_workbench::ActorRequestSnapshot>,
        query: crate::status_tool::StatusQuery,
    ) -> BoxFuture<'a, Result<String, WorkbenchExecutionFailure>> {
        Box::pin(async move {
            Ok(match query.view() {
                crate::status_tool::StatusView::Operation => {
                    let after = query.after().cloned();
                    match query.into_operation() {
                        Some(operation) => {
                            let reader =
                                self.environment.operation_reader.as_ref().ok_or_else(|| {
                                    workbench_failure(
                                        &[],
                                        0,
                                        1,
                                        ResidentActorWorkbenchError::ActorProtocol(
                                            "operation observation owner is unavailable".into(),
                                        ),
                                    )
                                })?;
                            reader(context.actor, operation)
                                .await
                                .map_err(|error| {
                                    workbench_failure(
                                        &[],
                                        0,
                                        1,
                                        ResidentActorWorkbenchError::ActorProtocol(
                                            error.to_string(),
                                        ),
                                    )
                                })?
                                .to_string()
                        }
                        None => self.operation_references_text(after.as_ref()),
                    }
                }
                crate::status_tool::StatusView::Changed => {
                    self.status_text(kernel, context.actor, StatusView::Concise, true)
                        .await
                }
                crate::status_tool::StatusView::Summary => {
                    self.status_text(kernel, context.actor, StatusView::Concise, false)
                        .await
                }
                crate::status_tool::StatusView::Revisions => {
                    source_effect::refresh_source_observation(
                        self.environment.source_inspection.clone(),
                        self.installed_tools.clone(),
                        self.runtime_observation.clone(),
                        issued_snapshot.cloned(),
                    )
                    .await;
                    self.revisions_status_text(kernel, context.actor).await
                }
                crate::status_tool::StatusView::Detailed => {
                    self.status_text(kernel, context.actor, StatusView::Expanded, false)
                        .await
                }
                crate::status_tool::StatusView::Lineage => {
                    self.status_text(kernel, context.actor, StatusView::Lineage, false)
                        .await
                }
                crate::status_tool::StatusView::Trace => {
                    self.status_text(kernel, context.actor, StatusView::Trace, false)
                        .await
                }
                crate::status_tool::StatusView::Watches => {
                    self.status_text(kernel, context.actor, StatusView::Watches, false)
                        .await
                }
                crate::status_tool::StatusView::Recovery => workbench
                    .status_discovery(
                        context.clone(),
                        crate::status_tool::StatusDiscovery::Recovery,
                    )
                    .await
                    .map_err(|error| workbench_failure(&[], 0, 1, error))?,
                crate::status_tool::StatusView::Bindings => workbench
                    .status_discovery(
                        context.clone(),
                        crate::status_tool::StatusDiscovery::Bindings,
                    )
                    .await
                    .map_err(|error| workbench_failure(&[], 0, 1, error))?,
                crate::status_tool::StatusView::Live => {
                    let bindings = workbench
                        .live_bindings(context.clone())
                        .await
                        .map_err(|error| workbench_failure(&[], 0, 1, error))?;
                    self.live_status_text(kernel, context.actor, &bindings)
                        .await
                }
            })
        })
    }

    #[inline(never)]
    pub(super) fn stage_workbench_reply<'a>(
        &'a mut self,
        kernel: &'a KernelContext,
        context: &'a ActorSessionContext,
        claim: crate::request::RequestReplyClaim,
        result: RootCustody,
        preview: Option<String>,
        boundary: Option<&'a crate::ContextCheckpointBoundary>,
        invocation: Option<&'a InvocationWork>,
        effects: Option<&'a mut WorkbenchEffectState>,
    ) -> BoxFuture<'a, Result<(), ResidentActorWorkbenchError>> {
        Box::pin(self.stage_request_reply(
            kernel, context, claim, result, preview, boundary, invocation, effects,
        ))
    }
}
