//! Heap-own independent operations in separate constructor frames.
//!
//! Admission and captured actor observations stay with the serial dispatcher.
//! Each factory constructs only its operation's future, before the polling adapter
//! receives it; moving a `Box::pin` around an already constructed future would
//! leave every branch's construction storage in the dispatcher's native frame.
use super::*;
use futures_util::future::BoxFuture;

type Effect = BoxFuture<'static, Result<ResidentOutcome, ResidentActorWorkbenchError>>;

impl<H, O> ResidentKernelBehavior<H, O>
where
    H: DispatchEffect<O> + Send + 'static,
    O: OutputSink + Sync + 'static,
{
    #[inline(never)]
    pub(super) fn independent_display_value<T>(
        environment: ResidentEnvironment<H, O>,
        context: ActorSessionContext,
        continuation: ResidentHole,
        value: T,
    ) -> Effect
    where
        T: tidepool_bridge::ToHaskell + Send + 'static,
    {
        Box::pin(async move {
            environment
                .runner
                .resume_value(context.clone(), continuation, value)
                .await
        })
    }

    #[inline(never)]
    pub(super) fn independent_console(
        environment: ResidentEnvironment<H, O>,
        context: ActorSessionContext,
        continuation: ResidentHole,
        text: String,
    ) -> Effect {
        Box::pin(async move {
            tracing::debug!(actor = ?context.actor, output = %crate::workbench_display::bounded_output(&text, 8192), "actor console");
            environment
                .runner
                .resume_unit(context.clone(), continuation)
                .await
        })
    }

    #[inline(never)]
    pub(super) fn independent_actor_local_context(
        environment: ResidentEnvironment<H, O>,
        context: ActorSessionContext,
        continuation: ResidentHole,
        input_origin: ActorInputOrigin,
    ) -> Effect {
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
    pub(super) fn independent_actor_context(
        environment: ResidentEnvironment<H, O>,
        context: ActorSessionContext,
        continuation: ResidentHole,
        descriptor: ActorDescriptor,
        bound_worktree: Option<String>,
        observation: crate::ActorRuntimeObservation,
    ) -> Effect {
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
    pub(super) fn independent_agent_inspect(
        environment: ResidentEnvironment<H, O>,
        kernel: KernelContext,
        context: ActorSessionContext,
        inspection: crate::resident_workbench::AgentInspectionBoundary,
    ) -> Effect {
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
    pub(super) fn independent_introspection(
        environment: ResidentEnvironment<H, O>,
        context: ActorSessionContext,
        continuation: ResidentHole,
        query: tidepool_runtime::session::NameQuery,
        kind: crate::resident_workbench::StructuredInspectionKind,
    ) -> Effect {
        Box::pin(async move {
            environment
                .runner
                .application_workbench()
                .resume_structured_introspection(context.clone(), continuation, query, kind)
                .await
        })
    }

    #[inline(never)]
    pub(super) fn independent_compiler_query(
        environment: ResidentEnvironment<H, O>,
        context: ActorSessionContext,
        continuation: ResidentHole,
        query: crate::resident_workbench::compiler_query::CompilerQuery,
    ) -> Effect {
        Box::pin(async move {
            environment
                .runner
                .application_workbench()
                .resume_compiler_query(context.clone(), continuation, query)
                .await
        })
    }

    #[inline(never)]
    pub(super) fn independent_world_scope_bindings(
        environment: ResidentEnvironment<H, O>,
        context: ActorSessionContext,
        continuation: ResidentHole,
        expected: Option<tidepool_runtime::session::ScopeProvenance>,
    ) -> Effect {
        Box::pin(async move {
            environment
                .runner
                .application_workbench()
                .resume_world_scope_bindings(context.clone(), continuation, expected)
                .await
        })
    }

    #[inline(never)]
    pub(super) fn independent_inspect_result(
        environment: ResidentEnvironment<H, O>,
        context: ActorSessionContext,
        continuation: ResidentHole,
        reference: tidepool_bridge_effects::RfResultReference,
    ) -> Effect {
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
    pub(super) fn independent_reflect_conversation(
        environment: ResidentEnvironment<H, O>,
        context: ActorSessionContext,
        continuation: ResidentHole,
        count: i64,
    ) -> Effect {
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
    pub(super) fn independent_agent_list(
        environment: ResidentEnvironment<H, O>,
        kernel: KernelContext,
        context: ActorSessionContext,
        continuation: ResidentHole,
    ) -> Effect {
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
    pub(super) fn independent_agent_share_observation(
        environment: ResidentEnvironment<H, O>,
        kernel: KernelContext,
        context: ActorSessionContext,
        continuation: ResidentHole,
        recipient: ActorRef,
        scope: ActorRef,
    ) -> Effect {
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
    pub(super) fn independent_response_poll(
        environment: ResidentEnvironment<H, O>,
        context: ActorSessionContext,
        poll: crate::request_effect::ResponsePoll,
    ) -> Effect {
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
                .resume_response_observation(
                    context.clone(),
                    poll.continuation,
                    observation,
                    snapshot,
                )
                .await
        })
    }

    #[inline(never)]
    pub(super) fn independent_watch_response_poll(
        environment: ResidentEnvironment<H, O>,
        context: ActorSessionContext,
        continuation: ResidentHole,
        watch: crate::WatchId,
        path: Vec<usize>,
        node: usize,
    ) -> Effect {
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
    pub(super) fn independent_progress_poll(
        environment: ResidentEnvironment<H, O>,
        context: ActorSessionContext,
        poll: crate::request_effect::ResponsePoll,
    ) -> Effect {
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
    pub(super) fn independent_request_update(
        environment: ResidentEnvironment<H, O>,
        context: ActorSessionContext,
        continuation: ResidentHole,
        request: crate::RequestId,
        message: String,
    ) -> Effect {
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
                        if let LocalResidentDeployment::RequestUpdate { delivery } =
                            error.into_inner()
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
    pub(super) fn independent_request_update_poll(
        environment: ResidentEnvironment<H, O>,
        context: ActorSessionContext,
        continuation: ResidentHole,
        update: crate::RequestUpdateId,
    ) -> Effect {
        Box::pin(async move {
            let outcome = environment.requests.observe_update(context.actor, update);
            environment
                .runner
                .resume_request_update(context.clone(), continuation, outcome)
                .await
        })
    }

    #[inline(never)]
    pub(super) fn independent_reply_poll(
        environment: ResidentEnvironment<H, O>,
        context: ActorSessionContext,
        poll: crate::request_effect::ReplyPoll,
    ) -> Effect {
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
    pub(super) fn independent_route_list(
        environment: ResidentEnvironment<H, O>,
        context: ActorSessionContext,
        continuation: ResidentHole,
    ) -> Effect {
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
    pub(super) fn independent_route_poll(
        environment: ResidentEnvironment<H, O>,
        context: ActorSessionContext,
        poll: crate::request_effect::WatchPoll,
    ) -> Effect {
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
    pub(super) fn independent_watch_poll(
        environment: ResidentEnvironment<H, O>,
        context: ActorSessionContext,
        poll: crate::request_effect::WatchPoll,
    ) -> Effect {
        Box::pin(async move {
            let observation = environment
                .requests
                .observe_watch(context.actor, poll.watch)
                .map(|observation| {
                    watch_pending_observation(&environment, poll.watch, observation)
                });
            environment
                .runner
                .resume_watch_observation(context.clone(), poll.continuation, observation)
                .await
        })
    }

    #[inline(never)]
    pub(super) fn independent_watch_progress_poll(
        environment: ResidentEnvironment<H, O>,
        context: ActorSessionContext,
        continuation: ResidentHole,
        watch: crate::WatchId,
        path: Vec<usize>,
        request: crate::RequestId,
        after: u64,
    ) -> Effect {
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
    pub(super) fn independent_watch_decision_poll(
        environment: ResidentEnvironment<H, O>,
        context: ActorSessionContext,
        continuation: ResidentHole,
        watch: crate::WatchId,
        path: Vec<usize>,
    ) -> Effect {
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
    pub(super) fn independent_command_completion_poll(
        environment: ResidentEnvironment<H, O>,
        context: ActorSessionContext,
        continuation: ResidentHole,
        watch: crate::WatchId,
        path: Vec<usize>,
        job: String,
    ) -> Effect {
        Box::pin(async move {
            let completion = environment
                .requests
                .observe_watch_snapshot_command(watch, &path, &job)
                .map_err(|error| {
                    ResidentActorWorkbenchError::ActorProtocol(format!(
                        "watch command snapshot unavailable: {error:?}"
                    ))
                })?;
            environment
                .runner
                .resume_value(context.clone(), continuation, completion)
                .await
        })
    }

    #[inline(never)]
    pub(super) fn independent_watch_release(
        environment: ResidentEnvironment<H, O>,
        context: ActorSessionContext,
        ephemeral_work: Option<Arc<InvocationWork>>,
        release: crate::request_effect::WatchForget,
    ) -> Effect {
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
    pub(super) fn independent_watch_forget(
        environment: ResidentEnvironment<H, O>,
        context: ActorSessionContext,
        forget: crate::request_effect::WatchForget,
    ) -> Effect {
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
    pub(super) fn independent_validate_spec(
        runner: ResidentActorRunner<H, O>,
        workbench: crate::ResidentActorWorkbench<H, O>,
        context: ActorSessionContext,
        continuation: ResidentHole,
        metadata: serde_json::Value,
        effects: Vec<crate::ActorEffectKey>,
        allowed: Vec<crate::ActorEffectKey>,
    ) -> BoxFuture<'static, commands::CommandResolution> {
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
    pub(super) fn independent_rich_view(
        environment: ResidentEnvironment<H, O>,
        context: ActorSessionContext,
        continuation: ResidentHole,
        slot: Result<u64, ResidentActorWorkbenchError>,
        view: serde_json::Value,
        publication: crate::FormPublication,
        interaction_control: Option<Arc<crate::WorkbenchExecutionControl>>,
    ) -> Effect {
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
    pub(super) fn independent_replace_spec(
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
    ) -> Effect {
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
    pub(super) fn independent_resume_source_attachment(
        environment: ResidentEnvironment<H, O>,
        context: ActorSessionContext,
        continuation: ResidentHole,
        result: Result<(), String>,
    ) -> Effect {
        Box::pin(async move {
            environment
                .runner
                .resume_value(context, continuation, result)
                .await
        })
    }

    #[inline(never)]
    pub(super) fn independent_resume_observation<T>(
        runner: ResidentActorRunner<H, O>,
        context: ActorSessionContext,
        continuation: ResidentHole,
        disposition: WorkbenchOperationDisposition,
        answer: T,
    ) -> BoxFuture<'static, commands::CommandResolution>
    where
        T: tidepool_bridge::ToHaskell + Send + 'static,
    {
        Box::pin(async move {
            commands::CommandResolution::settled(
                disposition,
                runner.resume_value(context, continuation, answer).await,
            )
        })
    }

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
            > = Self::independent_replace_spec(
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
            > = Self::independent_resume_source_attachment(
                environment,
                context,
                continuation,
                result,
            );
            Ok(commands::CommandResolution::ordinary(operation))
        })
    }
}
