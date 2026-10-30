//! Heap-own independent operations in separate constructor frames.
//!
//! Admission and captured actor observations stay with the serial dispatcher.
//! Each factory constructs only its operation's future, before the polling adapter
//! receives it; moving a `Box::pin` around an already constructed future would
//! leave every branch's construction storage in the dispatcher's native frame.
use super::*;
use futures_util::future::BoxFuture;

type Effect = BoxFuture<'static, Result<ResidentOutcome, ResidentActorWorkbenchError>>;

#[inline(never)]
pub(super) fn display_allowance<H, O>(
    environment: ResidentEnvironment<H, O>,
    context: ActorSessionContext,
    continuation: ResidentHole,
    allowance: i64,
) -> Effect
where
    H: DispatchEffect<O> + Send + 'static,
    O: OutputSink + Sync + 'static,
{
    Box::pin(async move {
        environment
            .runner
            .resume_value(context.clone(), continuation, allowance)
            .await
    })
}

#[inline(never)]
pub(super) fn display_published<H, O>(
    environment: ResidentEnvironment<H, O>,
    context: ActorSessionContext,
    continuation: ResidentHole,
    identity: (i64, i64, i64),
) -> Effect
where
    H: DispatchEffect<O> + Send + 'static,
    O: OutputSink + Sync + 'static,
{
    Box::pin(async move {
        environment
            .runner
            .resume_value(context.clone(), continuation, identity)
            .await
    })
}

#[inline(never)]
pub(super) fn display_expanded<H, O>(
    environment: ResidentEnvironment<H, O>,
    context: ActorSessionContext,
    continuation: ResidentHole,
    keys: Vec<(i64, String)>,
) -> Effect
where
    H: DispatchEffect<O> + Send + 'static,
    O: OutputSink + Sync + 'static,
{
    Box::pin(async move {
        environment
            .runner
            .resume_value(context.clone(), continuation, keys)
            .await
    })
}

#[inline(never)]
pub(super) fn console<H, O>(
    environment: ResidentEnvironment<H, O>,
    context: ActorSessionContext,
    continuation: ResidentHole,
    text: String,
) -> Effect
where
    H: DispatchEffect<O> + Send + 'static,
    O: OutputSink + Sync + 'static,
{
    Box::pin(async move {
        tracing::debug!(actor = ?context.actor, output = %crate::workbench_display::bounded_output(&text, 8192), "actor console");
        environment
            .runner
            .resume_unit(context.clone(), continuation)
            .await
    })
}

#[inline(never)]
pub(super) fn actor_local_context<H, O>(
    environment: ResidentEnvironment<H, O>,
    context: ActorSessionContext,
    continuation: ResidentHole,
    input_origin: ActorInputOrigin,
) -> Effect
where
    H: DispatchEffect<O> + Send + 'static,
    O: OutputSink + Sync + 'static,
{
    Box::pin(async move {
        environment
            .runner
            .resume_value(
                context.clone(),
                continuation,
                (actor_address(context.actor), input_origin),
            )
            .await
    })
}

#[inline(never)]
pub(super) fn actor_context<H, O>(
    environment: ResidentEnvironment<H, O>,
    context: ActorSessionContext,
    continuation: ResidentHole,
    descriptor: ActorDescriptor,
    bound_worktree: Option<String>,
    observation: crate::ActorRuntimeObservation,
) -> Effect
where
    H: DispatchEffect<O> + Send + 'static,
    O: OutputSink + Sync + 'static,
{
    Box::pin(async move {
        environment
            .runner
            .resume_actor_context(
                context.clone(),
                continuation,
                descriptor,
                bound_worktree,
                observation,
            )
            .await
    })
}

#[inline(never)]
pub(super) fn agent_inspect<H, O>(
    environment: ResidentEnvironment<H, O>,
    kernel: KernelContext,
    context: ActorSessionContext,
    inspection: crate::resident_workbench::AgentInspectionBoundary,
) -> Effect
where
    H: DispatchEffect<O> + Send + 'static,
    O: OutputSink + Sync + 'static,
{
    Box::pin(async move {
        let permitted = kernel
            .authorize_observe(inspection.target)
            .await
            .map_err(ResidentActorWorkbenchError::Directory)?;
        let records = environment.actors.lock().clone();
        let observation = records.get(&inspection.target).and_then(|record| {
            permitted.then(|| crate::resident_workbench::AgentRosterProjection {
                received: environment.requests.received_counts(inspection.target),
                requests: environment.requests.work_for_target(inspection.target),
                actor: inspection.target,
                descriptor: record.descriptor.clone(),
                bound_worktree: record.bound_worktree.clone(),
                terminal: record.lifecycle.retained_terminal().get(),
                runtime: record.runtime_observation.snapshot(),
            })
        });
        environment
            .runner
            .resume_agent_observation(context.clone(), inspection.continuation, observation)
            .await
    })
}

#[inline(never)]
pub(super) fn introspection<H, O>(
    environment: ResidentEnvironment<H, O>,
    context: ActorSessionContext,
    continuation: ResidentHole,
    query: tidepool_runtime::session::NameQuery,
    kind: crate::resident_workbench::StructuredInspectionKind,
) -> Effect
where
    H: DispatchEffect<O> + Send + 'static,
    O: OutputSink + Sync + 'static,
{
    Box::pin(async move {
        environment
            .runner
            .application_workbench()
            .resume_structured_introspection(context.clone(), continuation, query, kind)
            .await
    })
}

#[inline(never)]
pub(super) fn compiler_query<H, O>(
    environment: ResidentEnvironment<H, O>,
    context: ActorSessionContext,
    continuation: ResidentHole,
    query: crate::resident_workbench::compiler_query::CompilerQuery,
) -> Effect
where
    H: DispatchEffect<O> + Send + 'static,
    O: OutputSink + Sync + 'static,
{
    Box::pin(async move {
        environment
            .runner
            .application_workbench()
            .resume_compiler_query(context.clone(), continuation, query)
            .await
    })
}

#[inline(never)]
pub(super) fn world_scope_bindings<H, O>(
    environment: ResidentEnvironment<H, O>,
    context: ActorSessionContext,
    continuation: ResidentHole,
    expected: Option<tidepool_runtime::session::ScopeProvenance>,
) -> Effect
where
    H: DispatchEffect<O> + Send + 'static,
    O: OutputSink + Sync + 'static,
{
    Box::pin(async move {
        environment
            .runner
            .application_workbench()
            .resume_world_scope_bindings(context.clone(), continuation, expected)
            .await
    })
}

#[inline(never)]
pub(super) fn inspect_result<H, O>(
    environment: ResidentEnvironment<H, O>,
    context: ActorSessionContext,
    continuation: ResidentHole,
    reference: tidepool_bridge_effects::RfResultReference,
) -> Effect
where
    H: DispatchEffect<O> + Send + 'static,
    O: OutputSink + Sync + 'static,
{
    Box::pin(async move {
        let outcome = match environment.result_reader.clone() {
            Some(reader) => reader(context.actor, reference).await,
            None => Err(tidepool_bridge_effects::RfResultError::ResultUnbound),
        };
        environment
            .runner
            .resume_value(context, continuation, outcome)
            .await
    })
}

#[inline(never)]
pub(super) fn reflect_conversation<H, O>(
    environment: ResidentEnvironment<H, O>,
    context: ActorSessionContext,
    continuation: ResidentHole,
    count: i64,
) -> Effect
where
    H: DispatchEffect<O> + Send + 'static,
    O: OutputSink + Sync + 'static,
{
    Box::pin(async move {
        // The reader is called with the executing actor and nothing
        // else, so a caller cannot reach another conversation.
        let outcome = match environment.conversation_reader.clone() {
            Some(reader) => reader(context.actor, crate::conversation::requested(count)).await,
            None => Err(crate::ConversationUnavailable::Unbound),
        };
        environment
            .runner
            .resume_value(
                context.clone(),
                continuation,
                crate::conversation::reflection(outcome),
            )
            .await
    })
}

#[inline(never)]
pub(super) fn agent_list<H, O>(
    environment: ResidentEnvironment<H, O>,
    kernel: KernelContext,
    context: ActorSessionContext,
    continuation: ResidentHole,
) -> Effect
where
    H: DispatchEffect<O> + Send + 'static,
    O: OutputSink + Sync + 'static,
{
    Box::pin(async move {
        let records = environment.actors.lock().clone();
        let observable =
            observable_actors(&kernel, context.actor, records.keys().copied().collect())
                .await
                .map_err(ResidentActorWorkbenchError::Directory)?;
        let mut roster = records
            .iter()
            .filter(|(actor, _)| observable.contains(*actor))
            .map(
                |(actor, record)| crate::resident_workbench::AgentRosterProjection {
                    received: environment.requests.received_counts(*actor),
                    requests: environment.requests.work_for_target(*actor),
                    actor: *actor,
                    descriptor: record.descriptor.clone(),
                    bound_worktree: record.bound_worktree.clone(),
                    terminal: record.lifecycle.retained_terminal().get(),
                    runtime: record.runtime_observation.snapshot(),
                },
            )
            .collect::<Vec<_>>();
        roster.sort_by_key(|entry| (entry.actor.id, entry.actor.incarnation));
        environment
            .runner
            .resume_agent_roster(context.clone(), continuation, roster)
            .await
    })
}

#[inline(never)]
pub(super) fn agent_share_observation<H, O>(
    environment: ResidentEnvironment<H, O>,
    kernel: KernelContext,
    context: ActorSessionContext,
    continuation: ResidentHole,
    recipient: ActorRef,
    scope: ActorRef,
) -> Effect
where
    H: DispatchEffect<O> + Send + 'static,
    O: OutputSink + Sync + 'static,
{
    Box::pin(async move {
        let outcome = match kernel
            .share_observation(recipient, scope)
            .await
            .map_err(ResidentActorWorkbenchError::Directory)?
        {
            crate::local_actor::run_control::ObservationShareOutcome::RecipientUnavailable => {
                ObservationShareResult::RecipientUnavailable
            }
            crate::local_actor::run_control::ObservationShareOutcome::ScopeUnavailable => {
                ObservationShareResult::ScopeUnavailable
            }
            crate::local_actor::run_control::ObservationShareOutcome::Unauthorized => {
                ObservationShareResult::Unauthorized
            }
            crate::local_actor::run_control::ObservationShareOutcome::Shared => {
                ObservationShareResult::Shared
            }
        };
        environment
            .runner
            .resume_value(context.clone(), continuation, outcome)
            .await
    })
}

#[inline(never)]
pub(super) fn response_poll<H, O>(
    environment: ResidentEnvironment<H, O>,
    context: ActorSessionContext,
    poll: crate::request_effect::ResponsePoll,
) -> Effect
where
    H: DispatchEffect<O> + Send + 'static,
    O: OutputSink + Sync + 'static,
{
    Box::pin(async move {
        let observation = environment
            .requests
            .observe_response(context.actor, poll.request)
            .map(|observation| starting_observation(&environment, poll.request, observation));
        let (observation, snapshot) = match observation {
            Ok(crate::ResponseObservation::Ready) => match environment
                .requests
                .observe_response_result(context.actor, poll.request)
            {
                Ok(snapshot) => (Ok(crate::ResponseObservation::Ready), Some(snapshot)),
                Err(error) => (Err(error), None),
            },
            observation => (observation, None),
        };
        environment
            .runner
            .resume_response_observation(context.clone(), poll.continuation, observation, snapshot)
            .await
    })
}

#[inline(never)]
pub(super) fn watch_response_poll<H, O>(
    environment: ResidentEnvironment<H, O>,
    context: ActorSessionContext,
    continuation: ResidentHole,
    watch: crate::WatchId,
    path: Vec<usize>,
    node: usize,
) -> Effect
where
    H: DispatchEffect<O> + Send + 'static,
    O: OutputSink + Sync + 'static,
{
    Box::pin(async move {
        let observation = environment
            .requests
            .observe_watch_snapshot_response(watch, &path, node);
        environment
            .runner
            .resume_watch_response(context.clone(), continuation, observation)
            .await
    })
}

#[inline(never)]
pub(super) fn progress_poll<H, O>(
    environment: ResidentEnvironment<H, O>,
    context: ActorSessionContext,
    poll: crate::request_effect::ResponsePoll,
) -> Effect
where
    H: DispatchEffect<O> + Send + 'static,
    O: OutputSink + Sync + 'static,
{
    Box::pin(async move {
        let observation = environment
            .requests
            .observe_progress(context.actor, poll.request);
        environment
            .runner
            .resume_progress_observation(context.clone(), poll.continuation, observation)
            .await
    })
}

#[inline(never)]
pub(super) fn request_update<H, O>(
    environment: ResidentEnvironment<H, O>,
    context: ActorSessionContext,
    continuation: ResidentHole,
    request: crate::RequestId,
    message: String,
) -> Effect
where
    H: DispatchEffect<O> + Send + 'static,
    O: OutputSink + Sync + 'static,
{
    Box::pin(async move {
        let outcome = environment
            .requests
            .update_request(context.actor, request, message)
            .map(|(update, delivery)| {
                if let Err(error) = environment
                    .deployments
                    .try_send(LocalResidentDeployment::RequestUpdate { delivery })
                {
                    // A full channel and a closed one both mean the
                    // deployment owner cannot observe this update
                    // right now; treat them alike rather than
                    // silently keeping the update queued unseen.
                    if let LocalResidentDeployment::RequestUpdate { delivery } = error.into_inner()
                    {
                        if let Some(presentation) = delivery.begin() {
                            presentation.not_presented("deployment owner unavailable".into());
                        }
                    }
                }
                update.sequence as i64
            });
        environment
            .runner
            .resume_request_update(context.clone(), continuation, outcome)
            .await
    })
}

#[inline(never)]
pub(super) fn request_update_poll<H, O>(
    environment: ResidentEnvironment<H, O>,
    context: ActorSessionContext,
    continuation: ResidentHole,
    update: crate::RequestUpdateId,
) -> Effect
where
    H: DispatchEffect<O> + Send + 'static,
    O: OutputSink + Sync + 'static,
{
    Box::pin(async move {
        let outcome = environment.requests.observe_update(context.actor, update);
        environment
            .runner
            .resume_request_update(context.clone(), continuation, outcome)
            .await
    })
}

#[inline(never)]
pub(super) fn reply_poll<H, O>(
    environment: ResidentEnvironment<H, O>,
    context: ActorSessionContext,
    poll: crate::request_effect::ReplyPoll,
) -> Effect
where
    H: DispatchEffect<O> + Send + 'static,
    O: OutputSink + Sync + 'static,
{
    Box::pin(async move {
        let observation = environment
            .requests
            .observe_reply(context.actor, poll.request);
        environment
            .runner
            .resume_reply_observation(context.clone(), poll.continuation, observation)
            .await
    })
}

#[inline(never)]
pub(super) fn route_list<H, O>(
    environment: ResidentEnvironment<H, O>,
    context: ActorSessionContext,
    continuation: ResidentHole,
) -> Effect
where
    H: DispatchEffect<O> + Send + 'static,
    O: OutputSink + Sync + 'static,
{
    Box::pin(async move {
        let routes = environment
            .requests
            .list_routes(context.actor)
            .into_iter()
            .map(|id| {
                i64::try_from(id.0).map_err(|_| {
                    ResidentActorWorkbenchError::ActorProtocol(
                        "runtime route identity exceeds Haskell Int".into(),
                    )
                })
            })
            .collect::<Result<Vec<_>, _>>()?;
        environment
            .runner
            .resume_value(context.clone(), continuation, routes)
            .await
    })
}

#[inline(never)]
pub(super) fn route_poll<H, O>(
    environment: ResidentEnvironment<H, O>,
    context: ActorSessionContext,
    poll: crate::request_effect::WatchPoll,
) -> Effect
where
    H: DispatchEffect<O> + Send + 'static,
    O: OutputSink + Sync + 'static,
{
    Box::pin(async move {
        let state = environment
            .requests
            .observe_route(context.actor, poll.watch);
        environment
            .runner
            .resume_route_state(context.clone(), poll.continuation, state)
            .await
    })
}

#[inline(never)]
pub(super) fn watch_poll<H, O>(
    environment: ResidentEnvironment<H, O>,
    context: ActorSessionContext,
    poll: crate::request_effect::WatchPoll,
) -> Effect
where
    H: DispatchEffect<O> + Send + 'static,
    O: OutputSink + Sync + 'static,
{
    Box::pin(async move {
        let observation = environment
            .requests
            .observe_watch(context.actor, poll.watch)
            .map(|observation| watch_pending_observation(&environment, poll.watch, observation));
        environment
            .runner
            .resume_watch_observation(context.clone(), poll.continuation, observation)
            .await
    })
}

#[inline(never)]
pub(super) fn watch_progress_poll<H, O>(
    environment: ResidentEnvironment<H, O>,
    context: ActorSessionContext,
    continuation: ResidentHole,
    watch: crate::WatchId,
    path: Vec<usize>,
    request: crate::RequestId,
    after: u64,
) -> Effect
where
    H: DispatchEffect<O> + Send + 'static,
    O: OutputSink + Sync + 'static,
{
    Box::pin(async move {
        let observation = environment.requests.observe_watch_snapshot_progress(
            context.actor,
            watch,
            &path,
            request,
            after,
        );
        environment
            .runner
            .resume_progress_observation(context.clone(), continuation, observation)
            .await
    })
}

#[inline(never)]
pub(super) fn watch_decision_poll<H, O>(
    environment: ResidentEnvironment<H, O>,
    context: ActorSessionContext,
    continuation: ResidentHole,
    watch: crate::WatchId,
    path: Vec<usize>,
) -> Effect
where
    H: DispatchEffect<O> + Send + 'static,
    O: OutputSink + Sync + 'static,
{
    Box::pin(async move {
        let decision = environment
            .requests
            .observe_watch_snapshot_decision(watch, &path)
            .map_err(|error| {
                ResidentActorWorkbenchError::ActorProtocol(format!(
                    "retained watch decision unavailable: {error:?}"
                ))
            })?;
        environment
            .runner
            .resume_value(context.clone(), continuation, decision)
            .await
    })
}

#[inline(never)]
pub(super) fn command_report_poll<H, O>(
    environment: ResidentEnvironment<H, O>,
    context: ActorSessionContext,
    continuation: ResidentHole,
    watch: crate::WatchId,
    path: Vec<usize>,
    job: String,
) -> Effect
where
    H: DispatchEffect<O> + Send + 'static,
    O: OutputSink + Sync + 'static,
{
    Box::pin(async move {
        let report = environment
            .requests
            .observe_watch_snapshot_command(watch, &path, &job)
            .map_err(|error| {
                ResidentActorWorkbenchError::ActorProtocol(format!(
                    "watch command snapshot unavailable: {error:?}"
                ))
            })?;
        environment
            .runner
            .resume_value(context.clone(), continuation, report)
            .await
    })
}

#[inline(never)]
pub(super) fn watch_release<H, O>(
    environment: ResidentEnvironment<H, O>,
    context: ActorSessionContext,
    ephemeral_work: Option<Arc<InvocationWork>>,
    release: crate::request_effect::WatchForget,
) -> Effect
where
    H: DispatchEffect<O> + Send + 'static,
    O: OutputSink + Sync + 'static,
{
    Box::pin(async move {
        let released = environment
            .requests
            .release_transient_watch(context.actor, release.watch);
        if released.is_ok() || matches!(&released, Err(crate::ReplyError::Stale)) {
            if let Some(work) = ephemeral_work {
                work.release_transient_watch_membership(release.watch);
            }
        }
        let outcome = match released {
            Ok(notifications) => {
                publish_request_notifications(
                    &environment.requests,
                    &environment.deployments,
                    notifications,
                )
                .await;
                Ok(())
            }
            Err(error) => Err(error),
        };
        environment
            .runner
            .resume_value(
                context.clone(),
                release.continuation,
                crate::request_effect::ReplyResult(outcome),
            )
            .await
    })
}

#[inline(never)]
pub(super) fn watch_forget<H, O>(
    environment: ResidentEnvironment<H, O>,
    context: ActorSessionContext,
    forget: crate::request_effect::WatchForget,
) -> Effect
where
    H: DispatchEffect<O> + Send + 'static,
    O: OutputSink + Sync + 'static,
{
    Box::pin(async move {
        let outcome = environment
            .requests
            .forget_watch(context.actor, forget.watch);
        environment
            .runner
            .resume_watch_forget(context.clone(), forget.continuation, outcome)
            .await
    })
}

#[inline(never)]
pub(super) fn validate_spec<H, O>(
    runner: ResidentActorRunner<H, O>,
    workbench: crate::ResidentActorWorkbench<H, O>,
    context: ActorSessionContext,
    continuation: ResidentHole,
    metadata: serde_json::Value,
    effects: Vec<crate::ActorEffectKey>,
    allowed: Vec<crate::ActorEffectKey>,
) -> BoxFuture<'static, commands::CommandResolution>
where
    H: DispatchEffect<O> + Send + 'static,
    O: OutputSink + Sync + 'static,
{
    Box::pin(async move {
        let answer = workbench
            .validate_agent_spec(context.clone(), metadata, effects, allowed)
            .await;
        let disposition = if answer.is_ok() {
            WorkbenchOperationDisposition::Read
        } else {
            WorkbenchOperationDisposition::Rejected
        };
        commands::CommandResolution::settled(
            disposition,
            runner.resume_value(context, continuation, answer).await,
        )
    })
}
#[inline(never)]
pub(super) fn rich_view<H, O>(
    environment: ResidentEnvironment<H, O>,
    context: ActorSessionContext,
    continuation: ResidentHole,
    slot: Result<u64, ResidentActorWorkbenchError>,
    view: serde_json::Value,
    publication: crate::FormPublication,
    interaction_control: Option<Arc<crate::WorkbenchExecutionControl>>,
) -> Effect
where
    H: DispatchEffect<O> + Send + 'static,
    O: OutputSink + Sync + 'static,
{
    Box::pin(async move {
        let slot = slot?;
        let host = environment.form_host.as_ref().ok_or_else(|| {
            ResidentActorWorkbenchError::ActorProtocol("rich display has no host".into())
        })?;
        let publish = || host.display(&publication, slot, &view);
        let result = match interaction_control.as_ref() {
            Some(control) => control.admit_interaction(publish).ok_or_else(|| {
                ResidentActorWorkbenchError::ActorProtocol(
                    "rich display cancelled before publication".into(),
                )
            })?,
            None => publish(),
        };
        result.map_err(|cause| {
            ResidentActorWorkbenchError::ActorProtocol(format!("rich display: {cause:?}"))
        })?;
        environment.runner.resume_unit(context, continuation).await
    })
}
#[inline(never)]
pub(super) fn replace_spec<H, O>(
    environment: ResidentEnvironment<H, O>,
    context: ActorSessionContext,
    kernel: KernelContext,
    continuation: ResidentHole,
    target: ActorRef,
    definition: crate::SpecReplacementDefinition,
    authorized: Result<bool, crate::local_actor::run_control::DirectoryError>,
    installation_context: ActorSessionContext,
    installed: Arc<crate::resident_workbench::InstalledToolsState>,
    allowed: Vec<crate::ActorEffectKey>,
) -> Effect
where
    H: DispatchEffect<O> + Send + 'static,
    O: OutputSink + Sync + 'static,
{
    Box::pin(async move {
        let authorized = authorized.map_err(ResidentActorWorkbenchError::Directory)?;
        let result = if !authorized {
            Err(crate::SpecReplacementError::Unauthorized)
        } else if target == context.actor {
            install_explicit_replacement(
                environment.clone(),
                installation_context,
                installed,
                allowed,
                definition,
            )
            .await
        } else if let Some(actor) = kernel
            .resolve(target)
            .await
            .map_err(|error| ResidentActorWorkbenchError::Directory(error))?
            .filter(|actor| actor.terminal().get().is_none())
        {
            actor.replace_spec(definition).await
        } else {
            Err(crate::SpecReplacementError::Unavailable)
        };
        environment
            .runner
            .resume_spec_replacement(context, continuation, result)
            .await
    })
}
#[inline(never)]
pub(super) fn resume_source_attachment<H, O>(
    environment: ResidentEnvironment<H, O>,
    context: ActorSessionContext,
    continuation: ResidentHole,
    result: Result<(), String>,
) -> Effect
where
    H: DispatchEffect<O> + Send + 'static,
    O: OutputSink + Sync + 'static,
{
    Box::pin(async move {
        environment
            .runner
            .resume_value(context, continuation, result)
            .await
    })
}

impl<H, O> ResidentKernelBehavior<H, O>
where
    H: DispatchEffect<O> + Send + 'static,
    O: OutputSink + Sync + 'static,
{
    #[inline(never)]
    pub(super) fn admit_spec_replacement<'a>(
        &'a mut self,
        environment: ResidentEnvironment<H, O>,
        context: ActorSessionContext,
        kernel: KernelContext,
        descriptor: ActorDescriptor,
        continuation: ResidentHole,
        target: ActorRef,
        definition: crate::SpecReplacementDefinition,
    ) -> BoxFuture<'a, Result<BoxFuture<'static, commands::CommandResolution>, ResidentActorBoundary>>
    {
        Box::pin(async move {
            let authorized = kernel.authorize_control(target).await;
            let installed = self.installed_tools.clone();
            let installation_context = self.context(context.actor);
            let allowed = descriptor.capabilities().effect_keys().to_vec();
            let operation: futures_util::future::BoxFuture<
                'static,
                Result<ResidentOutcome, ResidentActorWorkbenchError>,
            > = independent_effects::replace_spec(
                environment,
                context,
                kernel,
                continuation,
                target,
                definition,
                authorized,
                installation_context,
                installed,
                allowed,
            );
            Ok(commands::CommandResolution::ordinary(operation))
        })
    }
    #[inline(never)]
    pub(super) fn admit_source_attachment<'a>(
        &'a mut self,
        environment: ResidentEnvironment<H, O>,
        context: ActorSessionContext,
        kernel: KernelContext,
        continuation: ResidentHole,
        owner: ActorRef,
        source: crate::request::sources::SourceBinding,
    ) -> BoxFuture<'a, Result<BoxFuture<'static, commands::CommandResolution>, ResidentActorBoundary>>
    {
        Box::pin(async move {
            let result = self.attach_source(&kernel, &context, owner, source).await;
            let operation: futures_util::future::BoxFuture<
                'static,
                Result<ResidentOutcome, ResidentActorWorkbenchError>,
            > = independent_effects::resume_source_attachment(
                environment,
                context,
                continuation,
                result,
            );
            Ok(commands::CommandResolution::ordinary(operation))
        })
    }
}

#[inline(never)]
pub(super) fn resume_observation<H, O, T>(
    runner: ResidentActorRunner<H, O>,
    context: ActorSessionContext,
    continuation: ResidentHole,
    disposition: WorkbenchOperationDisposition,
    answer: T,
) -> BoxFuture<'static, commands::CommandResolution>
where
    H: DispatchEffect<O> + Send + 'static,
    O: OutputSink + Sync + 'static,
    T: tidepool_bridge::ToHaskell + Send + 'static,
{
    Box::pin(async move {
        commands::CommandResolution::settled(
            disposition,
            runner.resume_value(context, continuation, answer).await,
        )
    })
}
