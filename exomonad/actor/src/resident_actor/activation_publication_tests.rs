use super::*;
use tidepool_runtime::session::ResidentError;

#[tokio::test]
async fn first_interactive_request_prepares_public_source_before_private_activation() {
    interrupt_during_preview(false, Interruption::None, true, false).await;
}

#[tokio::test]
async fn cancellation_during_original_preview_refuses_initial_provider_installation() {
    interrupt_during_preview(false, Interruption::Cancellation, true, false).await;
}

#[tokio::test]
async fn cancellation_during_original_preview_refuses_later_request_activation() {
    interrupt_during_preview(true, Interruption::Cancellation, false, false).await;
}

#[tokio::test]
async fn terminal_request_during_original_preview_retires_unpublished_input() {
    interrupt_during_preview(false, Interruption::TerminalRequest, false, false).await;
}

#[tokio::test]
async fn actor_retirement_during_original_preview_retires_unpublished_input() {
    interrupt_during_preview(false, Interruption::ActorRetirement, false, false).await;
}

#[tokio::test]
async fn fatal_original_preview_retires_input_and_staged_tool_installation() {
    interrupt_during_preview(false, Interruption::FatalPreview, true, false).await;
}

#[tokio::test]
async fn durable_cancellation_before_native_claim_preserves_public_owner_and_second_activation() {
    interrupt_during_preview(true, Interruption::Cancellation, false, true).await;
}

#[tokio::test]
async fn durable_fatal_preview_preserves_original_public_surface() {
    interrupt_during_preview(false, Interruption::FatalPreview, true, true).await;
}

#[derive(Clone, Copy)]
enum Interruption {
    None,
    Cancellation,
    TerminalRequest,
    ActorRetirement,
    FatalPreview,
}

async fn interrupt_during_preview(
    already_installed: bool,
    interruption: Interruption,
    genuine_preparation: bool,
    durable: bool,
) {
    crate::resident_workbench::with_test_compiler_owner(|_| {
        interrupt_during_preview_with_compiler_owner(
            already_installed,
            interruption,
            genuine_preparation,
            durable,
        )
    })
    .await;
}

async fn interrupt_during_preview_with_compiler_owner(
    already_installed: bool,
    interruption: Interruption,
    genuine_preparation: bool,
    durable: bool,
) {
    let mut fixture = invocation_work::tests::Fixture::start().await;
    let mut recovery = None;
    let (mut resident, mut context, source, mut parked, _root) =
        crate::resident_workbench::request_tests::activation_session_fixture(|lib| {
            if durable {
                let run = crate::recovery::recovery_test_fixture::RecoveryFixture::create(
                    lib.include_dir(),
                );
                tidepool_testing::with_settlement(|settlement| run.attach_root(lib, settlement));
                recovery = Some(run);
            }
        });
    let (hole, input) = parked.remove(0);
    let second =
        (durable && matches!(interruption, Interruption::Cancellation)).then(|| parked.remove(0));
    for (unused_hole, unused_input) in parked {
        let _ = resident
            .abort_continuation(unused_hole.cont_id())
            .expect("fixture native continuation abort");
        drop(unused_input);
    }
    let handles = resident.value_handle_count();
    context.actor = fixture.actor.identity();
    let source = if genuine_preparation {
        crate::resident_workbench::request_tests::with_named_activation_policy(source, _root.path())
    } else {
        source
    };
    let (boot_source, source_layers) =
        crate::resident_workbench::request_tests::generation_source_fixture(
            &source,
            Arc::new(_root),
        );
    let (selected_context, _boot_authority) = WorkbenchCompilationAuthority::admit(
        context,
        boot_source.clone(),
        None,
        Some(&source_layers),
    )
    .unwrap();
    context = selected_context;
    fixture.environment.source_inspection = Some(
        crate::SourceInspectionServices::from_source_layers(source_layers.clone()),
    );
    fixture.environment.source_layers = Some(source_layers);
    let machines = Arc::new(ActorMachineRegistry::new());
    fixture.environment.runner = ResidentActorRunner::new(
        Arc::clone(&machines),
        fixture
            .environment
            .runner
            .preparation_source()
            .with_config(|_| source),
    );
    let owner_actor = ActorRef::first(crate::ActorId(context.actor.id.0 + 100));
    let request_id = fixture
        .environment
        .requests
        .reserve(owner_actor, context.actor);
    fixture
        .environment
        .requests
        .mark_queued(owner_actor, context.actor, request_id)
        .unwrap();
    let request = crate::interactive_session::InteractiveSessionRequest {
        type_evidence: input.type_evidence().clone(),
        request: request_id,
        initial_user_message: None,
        input_type: "Int -> Int".into(),
        response: crate::ResponseExpectation::new("()"),
        siblings: Vec::new(),
    };
    let mut descriptor = ActorDescriptor::new("activation cancellation", context.placement);
    let durable_owner = durable.then(|| {
        let path = tidepool_repr::ActorPath::parse("root/activation-cancellation").unwrap();
        descriptor = descriptor
            .clone()
            .with_actor_path(path.clone())
            .with_persistence_policy(crate::ActorPersistencePolicy::Durable);
        tidepool_runtime::session::RecoveryPublicOwner::new(&path, context.actor.incarnation.0)
            .unwrap()
    });
    let original_public = resident
        .public_visibility_snapshot_in(context.placement.lexical_scope)
        .unwrap();
    machines.insert_idle(context.placement.session, Box::new(resident));
    fixture
        .kernel
        .lifecycle()
        .configure_resident(
            context.clone(),
            descriptor.clone(),
            None,
            Arc::new(fixture.environment.runner.clone()),
            None,
            None,
        )
        .await
        .unwrap();
    if durable {
        fixture
            .kernel
            .lifecycle()
            .publish_public_owner(None)
            .await
            .unwrap();
    }
    let owner = fixture
        .kernel
        .lifecycle()
        .public_owner(None, false)
        .await
        .unwrap();
    // Durable owner initialization publishes its own epoch before activation.
    // Verify that transition separately, then fence the activation against it.
    let initialized_public = registered_public_visibility(&machines, &context);
    assert_visibility_payload_unchanged(&initialized_public, &original_public);
    assert_eq!(
        initialized_public.epoch,
        original_public.epoch + u64::from(durable)
    );
    let original_public = initialized_public;
    let original_manifest = durable_owner
        .as_ref()
        .map(|owner| recovery.as_ref().unwrap().public_owner(owner));
    let mut behavior = ResidentKernelBehavior::with_boot(
        descriptor.clone(),
        fixture.environment.clone(),
        ResidentBoot::Workbench,
        Vec::new(),
    );
    // This fixture invokes the resident method directly after configuring the
    // real owner, so retain the exact handle that production start installs.
    behavior.lifecycle = Some(fixture.kernel.lifecycle().clone());
    behavior.spawn_source = Some(boot_source.clone());
    behavior
        .select_initial_configuration(&context)
        .await
        .unwrap();
    behavior.policy_installed = already_installed;
    fixture.environment.actors.lock().insert(
        context.actor,
        ResidentActorRecord {
            installed_tools: behavior.installed_tools.clone(),
            lifecycle: fixture.kernel.lifecycle().clone(),
            fresh_context_seed: None,
            workbench_executions: behavior.workbench_executions.clone(),
            source_slots: behavior.sources.clone(),
            interactive_policy_installed: already_installed,
            descriptor: descriptor.clone(),
            bound_worktree: None,
            runtime_observation: behavior.runtime_observation.clone(),
            scheduler_root: true,
            displays: Default::default(),
        },
    );
    let (entered, mut entered_rx) = tokio::sync::mpsc::unbounded_channel();
    let (release, release_rx) = std::sync::mpsc::channel();
    let release_rx = Mutex::new(release_rx);
    let staged_tools = Arc::new(Mutex::new(None));
    let observed_tools = Arc::clone(&staged_tools);
    let issued_sources = Arc::new(Mutex::new(Vec::new()));
    let observed_sources = Arc::clone(&issued_sources);
    behavior.activation_preview_observer = Some(Arc::new(move |observation| {
        use crate::resident_workbench::ActivationPublicationObservation;
        let mounted = match observation {
            ActivationPublicationObservation::InputMounted(mounted) => mounted,
            ActivationPublicationObservation::NativeClaimed
            | ActivationPublicationObservation::RendererProducer
            | ActivationPublicationObservation::RendererWaiting
            | ActivationPublicationObservation::RendererSealed
            | ActivationPublicationObservation::RendererSelected(_)
            | ActivationPublicationObservation::NativeSettled(_) => return Ok(()),
            ActivationPublicationObservation::ToolsPrepared {
                source_originals,
                tools,
                dispatch,
                lexical,
                scope,
            } => {
                assert!(genuine_preparation);
                assert_eq!(
                    source_originals.len(),
                    1,
                    "named policy issues its exact source original"
                );
                assert_eq!(source_originals[0].public_root().unit, "main");
                assert_eq!(
                    source_originals[0].public_root().module,
                    "ActivationAgentSpec"
                );
                *observed_sources.lock() = source_originals.to_vec();
                assert!(observed_tools
                    .lock()
                    .replace((tools, dispatch, lexical, scope))
                    .is_none());
                return Ok(());
            }
        };
        let certificate = mounted.interface().value_interface_certificate();
        entered
            .send((
                mounted.binding(),
                certificate.owner(),
                Arc::downgrade(&certificate),
                Arc::downgrade(mounted.interface()),
            ))
            .unwrap();
        release_rx
            .lock()
            .recv_timeout(std::time::Duration::from_secs(60))
            .expect("test must release original preview");
        if matches!(interruption, Interruption::FatalPreview) {
            return Err(ResidentActorWorkbenchError::InputCompilation {
                stage: crate::resident_workbench::ActivationCompileStage::Preview,
                error: tidepool_runtime::CompileError::ExtractFailed(
                    "injected fatal preview boundary".into(),
                ),
            });
        }
        Ok(())
    }));
    let genuine_installation = if matches!(interruption, Interruption::FatalPreview) {
        let installation = behavior
            .prepare_interactive_policy(&fixture.kernel, &context, None)
            .await
            .unwrap();
        let issued = installation
            .installation
            .prepared_tools
            .as_ref()
            .expect("genuine installer issued its handler lease");
        let acquisition = issued
            .toolset_acquisition()
            .expect("genuine installer retains its source acquisition")
            .clone();
        assert_eq!(
            installation.installation.toolset_acquisition(),
            Some(&acquisition)
        );
        // The observer envelope keeps the exact origin after handler custody
        // leaves the envelope, without retaining the transferred lease.
        let mut observation = installation.installation.clone();
        let transferred = observation.prepared_tools.take().unwrap();
        assert_eq!(
            observation.toolset_acquisition(),
            transferred.toolset_acquisition()
        );
        drop(transferred);
        assert_eq!(observation.toolset_acquisition(), Some(&acquisition));
        drop(observation);
        Some(installation)
    } else {
        None
    };
    let mut bootstrap = fixture
        .environment
        .runner
        .begin_public_bootstrap(context.clone(), owner.clone())
        .await
        .unwrap();
    let prepared = genuine_installation
        .map(|installation| PreparedInteractivePublication {
            owner: owner.clone(),
            bootstrap: bootstrap.take(),
            installation,
        })
        .or_else(|| {
            (!already_installed && !genuine_preparation).then(|| PreparedInteractivePublication {
                owner,
                bootstrap: bootstrap.take(),
                installation: PreparedInteractiveInstallation {
                    source: boot_source.clone(),
                    source_originals: Vec::new(),
                    installation: LocalResidentInstallation {
                        prepared_tools: None,
                        prepared_prompts: None,
                        toolset_acquisition: None,
                        actor: fixture.actor.clone(),
                        label: descriptor.display_label().into_owned(),
                        policy: Arc::new(crate::ResidentInteractivePolicy::local(
                            fixture.actor.clone(),
                        )),
                        initial_user_message: None,
                        fresh_context_seed: None,
                        spawn_admission: None,
                        launch_worktrees: Vec::new(),
                        worktree_custody: None,
                        capabilities: descriptor.capabilities().clone(),
                        reasoning: None,
                        model: None,
                        instructions: None,
                        creator: None,
                        checkpoint_boundary: None,
                        checkpoint: None,
                        checkpoint_attachment: None,
                        supervisor_parent: None,
                        context_parent: None,
                        runtime_observation: behavior.runtime_observation.clone(),
                    },
                },
            })
        });
    let cancellation = async {
        let mounted = entered_rx.recv().await.expect("original input mounted");
        match interruption {
            Interruption::Cancellation => {
                let (outcome, notification) = fixture
                    .environment
                    .requests
                    .cancel_request(
                        owner_actor,
                        request_id,
                        crate::CancellationReason::RequesterCancelled,
                    )
                    .unwrap();
                assert_eq!(outcome, crate::CancelRequestOutcome::Requested);
                assert_eq!(notification.unwrap().request, request_id);
            }
            Interruption::TerminalRequest => {
                fixture.environment.requests.actor_stopped(
                    context.actor,
                    &ActorTerminal {
                        kind: crate::ActorExitKind::Cancelled,
                        summary: "terminal during original preview".into(),
                        diagnostic: None,
                    },
                );
            }
            Interruption::None | Interruption::FatalPreview => {}
            Interruption::ActorRetirement => {
                fixture
                    .kernel
                    .retained_exit()
                    .request_shutdown(ActorTerminal {
                        kind: crate::ActorExitKind::Cancelled,
                        summary: "retirement during original preview".into(),
                        diagnostic: None,
                    });
                fixture.kernel.lifecycle().close().await.unwrap();
            }
        }
        assert!(fixture.deployments.try_recv().is_err());
        release.send(()).unwrap();
        mounted
    };
    let activation_context = if matches!(interruption, Interruption::None) {
        let deployment = descriptor
            .clone()
            .with_source_dependency(context.source_dependency().clone())
            .session_context(context.actor);
        assert!(matches!(
            deployment.source_layer,
            crate::ActorSourceRoots::Deployment(_)
        ));
        deployment
    } else {
        context.clone()
    };
    let (parked, (binding, module, certificate, interface)) = {
        let park = behavior.park_interactive(
            &fixture.kernel,
            &activation_context,
            crate::ResidentInteractiveSession {
                request,
                hole,
                input,
            },
            prepared,
        );
        tokio::pin!(park);
        let mounted = tokio::select! {
            biased;
            mounted = cancellation => mounted,
            early = &mut park => match early {
                Err(error) => panic!("activation refused before preview observer: {error:?}"),
                Ok(InteractivePark::Parked) => panic!("activation parked before preview observer"),
                Ok(InteractivePark::Cancelled(request)) => panic!("activation cancelled before preview observer: {request:?}"),
            },
        };
        (park.await, mounted)
    };
    if matches!(interruption, Interruption::None) {
        assert!(matches!(parked.unwrap(), InteractivePark::Parked));
        assert!(behavior.policy_installed);
        assert!(behavior.installed_tools.current().is_some());
        assert!(matches!(&behavior.standing,
            ResidentStanding::Interactive(awaiting) if awaiting.request.request == request_id));
        assert!(behavior.outstanding_interactive.is_some());
        assert!(fixture.environment.actors.lock()[&context.actor].interactive_policy_installed);
        let mut receipt = machines
            .checkout_run(context.placement.session)
            .unwrap()
            .detach();
        let resident = receipt.machine();
        assert_eq!(
            resident
                .current_binding_in(context.placement.lexical_scope, "sessionInput")
                .unwrap()
                .0,
            binding,
            "the initial request publishes its exact original input"
        );
        let selected = resident
            .compile_view_in(context.placement.lexical_scope)
            .unwrap()
            .exact_declaration_context()
            .unwrap()
            .published_source_original_selections()
            .unwrap();
        let incoming = issued_sources.lock();
        assert_eq!(incoming.len(), 1);
        for expected in incoming.iter() {
            assert!(
                selected
                    .iter()
                    .any(|actual| actual.same_authenticated_selection(expected)),
                "the initial public surface retains the exact newly issued policy selection"
            );
        }
        drop(incoming);
        let tools = behavior.installed_tools.current().unwrap();
        assert_eq!(tools.actor(), context.actor);
        assert!(tools.tools().is_some());
        assert!(
            staged_tools.lock().is_some(),
            "the first request ran real policy preparation"
        );
        resident.close_realm(context.placement.resource_scope);
        let holes = resident
            .parked_holes()
            .into_iter()
            .map(str::to_owned)
            .collect();
        receipt.restore_suspended(holes);
        fixture.finish().await;
        return;
    }
    match interruption {
        Interruption::None => unreachable!("successful activation handled above"),
        Interruption::Cancellation => assert!(
            matches!(parked.unwrap(), InteractivePark::Cancelled(actual) if actual == request_id)
        ),
        Interruption::TerminalRequest => assert!(matches!(
            parked,
            Err(ResidentActorWorkbenchError::ActorProtocol(_))
        )),
        Interruption::ActorRetirement => assert!(matches!(
            parked,
            Err(ResidentActorWorkbenchError::RetiredBeforeAdmission(_))
        )),
        Interruption::FatalPreview => {
            let Err(ResidentActorWorkbenchError::ActivationBindingCommitted {
                binding: actual,
                source,
            }) = parked
            else {
                panic!("fatal preview must preserve its committed binding and original error")
            };
            assert_eq!(actual, binding);
            assert!(matches!(
                *source,
                ResidentActorWorkbenchError::InputCompilation {
                    stage: crate::resident_workbench::ActivationCompileStage::Preview,
                    error: tidepool_runtime::CompileError::ExtractFailed(_),
                }
            ));
        }
    }
    assert!(fixture.deployments.try_recv().is_err());
    if genuine_preparation {
        assert!(behavior.installed_tools.current().is_none());
    }
    assert!(behavior.outstanding_interactive.is_none());
    assert!(matches!(behavior.standing, ResidentStanding::Boot));
    assert!(behavior.assignment_base.is_none());
    assert_eq!(behavior.policy_installed, already_installed);
    assert!(behavior
        .runtime_observation
        .snapshot()
        .request_activation
        .is_none());
    assert_eq!(
        fixture.environment.actors.lock()[&context.actor].interactive_policy_installed,
        already_installed,
    );
    let mut receipt = machines
        .checkout_run(context.placement.session)
        .unwrap()
        .detach();
    let resident = receipt.machine();
    resident.value_handle_count();
    assert_visibility_unchanged(
        &resident
            .public_visibility_snapshot_in(context.placement.lexical_scope)
            .unwrap(),
        &original_public,
    );
    if let Some(original) = original_manifest {
        assert_eq!(
            recovery
                .as_ref()
                .unwrap()
                .public_owner(durable_owner.as_ref().unwrap()),
            original
        );
    }
    if let Some(owner) = &durable_owner {
        let source = context.source_dependency().source_lease().unwrap();
        let settled = resident
            .with_source_compiler_transaction(
                source.original_source().clone(),
                tidepool_toolchain::artifacts::CompileWorkload::Foreground,
                tidepool_runtime::CompilerTransactionCancellation::new(),
                None,
                |_| {},
                |resident, _| {
                    resident.begin_durable_private_execution(owner, context.placement.lexical_scope)
                },
            )
            .unwrap();
        assert_eq!(
            settled.close(),
            &tidepool_runtime::CompilerTransactionClose::NotStarted
        );
        settled
            .into_outcome()
            .action
            .expect("refused activation keeps the exact durable owner admissible");
    }
    assert!(resident
        .current_binding_in(context.placement.lexical_scope, "sessionInput")
        .is_none());
    assert!(resident
        .retain_binding_custody_in(context.placement.lexical_scope, "sessionInput", binding)
        .unwrap()
        .is_none());
    let view = resident
        .compile_view_in(context.placement.lexical_scope)
        .unwrap();
    assert!(!view.reachable_values().contains(&module));
    assert!(
        certificate.upgrade().is_none(),
        "cancelled input releases its checked interface"
    );
    assert!(interface.upgrade().is_none());
    // Even without an installer, the real preview installs a program whose
    // code roots persist until collection. Affine request custody must expire
    // at refusal independently of that compilation residency.
    if genuine_preparation {
        let (tools, dispatch, lexical, scope) = staged_tools
            .lock()
            .take()
            .expect("genuine preparation exposes its exact installation custody");
        assert!(tools.upgrade().is_none(), "refusal drops the staged tools");
        assert!(
            dispatch.upgrade().is_none(),
            "refusal drops the rooted dispatcher"
        );
        assert!(
            lexical.upgrade().is_none(),
            "refusal drops the exact lexical lease"
        );
        assert!(
            resident.compile_view_in(scope).is_none(),
            "dropped installer scope is retired"
        );
    } else {
        assert!(staged_tools.lock().is_none());
    }
    assert_eq!(
        resident.value_handle_count(),
        handles - 1,
        "refusal releases the adopted input handle and every temporary installer handle"
    );
    let cleanup_roots = resident.persistent_roots_count();
    resident.retire_binding_owner(binding);
    assert_eq!(
        resident.persistent_roots_count(),
        cleanup_roots,
        "exact cleanup is idempotent"
    );
    assert_eq!(resident.value_handle_count(), handles - 1);
    if second.is_none() {
        resident.close_realm(context.placement.resource_scope);
        assert_eq!(resident.parked_count(), 0);
        assert_eq!(resident.outstanding_custody(), 0);
    }
    let holes = resident
        .parked_holes()
        .into_iter()
        .map(str::to_owned)
        .collect();
    receipt.restore_suspended(holes);
    if matches!(interruption, Interruption::Cancellation) {
        let claim = fixture
            .environment
            .requests
            .begin_cancellation_acknowledgement(context.actor, request_id)
            .unwrap();
        fixture
            .environment
            .requests
            .finish_cancellation_acknowledgement(claim);
        assert_eq!(
            fixture
                .environment
                .requests
                .observe_reply(context.actor, request_id),
            Ok(crate::ReplyObservation::Closed)
        );
    }
    if let Some((hole, input)) = second {
        behavior.activation_preview_observer = None;
        let second_request = fixture
            .environment
            .requests
            .reserve(owner_actor, context.actor);
        fixture
            .environment
            .requests
            .mark_queued(owner_actor, context.actor, second_request)
            .unwrap();
        let request = crate::interactive_session::InteractiveSessionRequest {
            type_evidence: input.type_evidence().clone(),
            request: second_request,
            initial_user_message: None,
            input_type: "Int -> Int".into(),
            response: crate::ResponseExpectation::new("()"),
            siblings: Vec::new(),
        };
        assert!(matches!(
            behavior
                .park_interactive(
                    &fixture.kernel,
                    &context,
                    crate::ResidentInteractiveSession {
                        request,
                        hole,
                        input
                    },
                    None
                )
                .await
                .unwrap(),
            InteractivePark::Parked
        ));
        let mut receipt = machines
            .checkout_run(context.placement.session)
            .unwrap()
            .detach();
        let resident = receipt.machine();
        let source = context.source_dependency().source_lease().unwrap();
        let settled = resident
            .with_source_compiler_transaction(
                source.original_source().clone(),
                tidepool_toolchain::artifacts::CompileWorkload::Foreground,
                tidepool_runtime::CompilerTransactionCancellation::new(),
                None,
                |_| {},
                |resident, _| {
                    resident.begin_durable_private_execution(
                        durable_owner.as_ref().unwrap(),
                        context.placement.lexical_scope,
                    )
                },
            )
            .unwrap();
        assert_eq!(
            settled.close(),
            &tidepool_runtime::CompilerTransactionClose::NotStarted
        );
        settled
            .into_outcome()
            .action
            .expect("second actual activation publishes a matching durable/local public surface");
        assert!(resident
            .current_binding_in(context.placement.lexical_scope, "sessionInput")
            .is_some());
        resident.close_realm(context.placement.resource_scope);
        let holes = resident
            .parked_holes()
            .into_iter()
            .map(str::to_owned)
            .collect();
        receipt.restore_suspended(holes);
    }
    fixture.finish().await;
}

#[tokio::test]
async fn durable_late_cancellation_retains_committed_input_and_suppresses_provider() {
    native_operation_sequence(true, NativeFailure::None, false).await;
}

#[tokio::test]
async fn ephemeral_late_cancellation_retains_committed_input_and_suppresses_provider() {
    native_operation_sequence(false, NativeFailure::None, false).await;
}

#[tokio::test]
async fn durable_waiter_drop_settles_native_request_before_join_delivery() {
    native_operation_sequence(true, NativeFailure::None, true).await;
}

#[tokio::test]
async fn ephemeral_waiter_drop_settles_native_request_before_join_delivery() {
    native_operation_sequence(false, NativeFailure::None, true).await;
}

#[tokio::test]
async fn durable_statement_refusal_releases_request_fence_after_waiter_drop() {
    native_operation_sequence(true, NativeFailure::StatementRefusal, true).await;
}

#[tokio::test]
async fn durable_commit_error_keeps_provider_and_request_fenced_after_waiter_drop() {
    native_operation_sequence(true, NativeFailure::CommitError, true).await;
}

#[derive(Clone, Copy)]
enum NativeFailure {
    None,
    StatementRefusal,
    CommitError,
}

async fn native_operation_sequence(durable: bool, failure: NativeFailure, drop_waiter: bool) {
    crate::resident_workbench::with_test_compiler_owner(|_| {
        native_operation_sequence_with_compiler_owner(durable, failure, drop_waiter)
    })
    .await;
}

async fn native_operation_sequence_with_compiler_owner(
    durable: bool,
    failure: NativeFailure,
    drop_waiter: bool,
) {
    use crate::resident_workbench::ActivationPublicationObservation;
    use tidepool_runtime::session::PublicManifestCommit;

    let mut fixture = invocation_work::tests::Fixture::start().await;
    let mut recovery = None;
    let (mut resident, mut context, source, mut parked, _source_root) =
        crate::resident_workbench::request_tests::activation_session_fixture(|lib| {
            if durable {
                let run = crate::recovery::recovery_test_fixture::RecoveryFixture::create(
                    lib.include_dir(),
                );
                tidepool_testing::with_settlement(|settlement| run.attach_root(lib, settlement));
                recovery = Some(run);
            }
        });
    let (hole, input) = parked.remove(0);
    for (hole, input) in parked {
        let _ = resident
            .abort_continuation(hole.cont_id())
            .expect("fixture native continuation abort");
        drop(input);
    }
    context.actor = fixture.actor.identity();
    let (boot_source, source_layers) =
        crate::resident_workbench::request_tests::generation_source_fixture(
            &source,
            Arc::new(_source_root),
        );
    let (selected_context, _boot_authority) = WorkbenchCompilationAuthority::admit(
        context,
        boot_source.clone(),
        None,
        Some(&source_layers),
    )
    .unwrap();
    context = selected_context;
    fixture.environment.source_inspection = Some(
        crate::SourceInspectionServices::from_source_layers(source_layers.clone()),
    );
    fixture.environment.source_layers = Some(source_layers);
    let mut descriptor = ActorDescriptor::new("native activation", context.placement);
    let durable_owner = durable.then(|| {
        let path = tidepool_repr::ActorPath::parse("root/native-activation").unwrap();
        descriptor = descriptor
            .clone()
            .with_actor_path(path.clone())
            .with_persistence_policy(crate::ActorPersistencePolicy::Durable);
        tidepool_runtime::session::RecoveryPublicOwner::new(&path, context.actor.incarnation.0)
            .unwrap()
    });
    let original_public = resident
        .public_visibility_snapshot_in(context.placement.lexical_scope)
        .unwrap();
    let machines = Arc::new(ActorMachineRegistry::new());
    machines.insert_idle(context.placement.session, Box::new(resident));
    fixture.environment.runner = ResidentActorRunner::new(
        machines.clone(),
        fixture
            .environment
            .runner
            .preparation_source()
            .with_config(|_| source),
    );
    fixture
        .kernel
        .lifecycle()
        .configure_resident(
            context.clone(),
            descriptor.clone(),
            None,
            Arc::new(fixture.environment.runner.clone()),
            None,
            None,
        )
        .await
        .unwrap();
    if durable {
        fixture
            .kernel
            .lifecycle()
            .publish_public_owner(None)
            .await
            .unwrap();
    }
    let owner = fixture
        .kernel
        .lifecycle()
        .public_owner(None, false)
        .await
        .unwrap();
    // Durable owner initialization publishes its own epoch before activation.
    // Verify that transition separately, then fence the activation against it.
    let initialized_public = registered_public_visibility(&machines, &context);
    assert_visibility_payload_unchanged(&initialized_public, &original_public);
    assert_eq!(
        initialized_public.epoch,
        original_public.epoch + u64::from(durable)
    );
    let original_public = initialized_public;
    let original_manifest = durable_owner
        .as_ref()
        .map(|owner| recovery.as_ref().unwrap().public_owner(owner));
    let mut behavior = ResidentKernelBehavior::with_boot(
        descriptor.clone(),
        fixture.environment.clone(),
        ResidentBoot::Workbench,
        Vec::new(),
    );
    // Match production start's cached handle for the genuinely configured owner.
    behavior.lifecycle = Some(fixture.kernel.lifecycle().clone());
    behavior.spawn_source = Some(boot_source);
    behavior
        .select_initial_configuration(&context)
        .await
        .unwrap();
    behavior.policy_installed = true;
    fixture.environment.actors.lock().insert(
        context.actor,
        ResidentActorRecord {
            installed_tools: behavior.installed_tools.clone(),
            lifecycle: fixture.kernel.lifecycle().clone(),
            fresh_context_seed: None,
            workbench_executions: behavior.workbench_executions.clone(),
            source_slots: behavior.sources.clone(),
            interactive_policy_installed: true,
            descriptor,
            bound_worktree: None,
            runtime_observation: behavior.runtime_observation.clone(),
            scheduler_root: true,
            displays: Default::default(),
        },
    );
    let requester = ActorRef::first(crate::ActorId(context.actor.id.0 + 100));
    let request_id = fixture
        .environment
        .requests
        .reserve(requester, context.actor);
    fixture
        .environment
        .requests
        .mark_queued(requester, context.actor, request_id)
        .unwrap();
    let request = crate::interactive_session::InteractiveSessionRequest {
        type_evidence: input.type_evidence().clone(),
        request: request_id,
        initial_user_message: None,
        input_type: "Int -> Int".into(),
        response: crate::ResponseExpectation::new("()"),
        siblings: Vec::new(),
    };
    #[derive(Debug)]
    enum ObservedCommit {
        Ephemeral,
        Durable,
        Refused,
        RecoveryRequired,
        Cancelled,
    }
    enum NativeEvent {
        Claimed,
        Settled(ObservedCommit),
    }
    let (native_tx, mut native_rx) = tokio::sync::mpsc::unbounded_channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let release_rx = Mutex::new(release_rx);
    let recovery_observer = recovery.clone();
    behavior.activation_preview_observer = Some(Arc::new(move |observation| {
        match observation {
            ActivationPublicationObservation::NativeClaimed => {
                native_tx.send(NativeEvent::Claimed).unwrap();
                release_rx
                    .lock()
                    .recv_timeout(std::time::Duration::from_secs(60))
                    .unwrap();
                match failure {
                    NativeFailure::None => {}
                    NativeFailure::StatementRefusal => {
                        recovery_observer.as_ref().unwrap().refuse_writes()
                    }
                    NativeFailure::CommitError => {
                        recovery_observer.as_ref().unwrap().fail_commits()
                    }
                }
            }
            ActivationPublicationObservation::NativeSettled(commit) => {
                if !matches!(failure, NativeFailure::None) {
                    recovery_observer.as_ref().unwrap().clear_commit_failure();
                }
                let observed = match commit {
                    PublicManifestCommit::Ephemeral => ObservedCommit::Ephemeral,
                    PublicManifestCommit::Durable => ObservedCommit::Durable,
                    PublicManifestCommit::Refused { .. } => ObservedCommit::Refused,
                    PublicManifestCommit::RecoveryRequired { .. } => {
                        ObservedCommit::RecoveryRequired
                    }
                    PublicManifestCommit::Cancelled => ObservedCommit::Cancelled,
                };
                native_tx.send(NativeEvent::Settled(observed)).unwrap();
                // Native disposition is already settled, and the JoinHandle
                // cannot deliver while this owned blocking operation waits.
                release_rx
                    .lock()
                    .recv_timeout(std::time::Duration::from_secs(60))
                    .unwrap();
            }
            _ => {}
        }
        Ok(())
    }));
    let mut park = Some(Box::pin(behavior.park_interactive(
        &fixture.kernel,
        &context,
        crate::ResidentInteractiveSession {
            request,
            hole,
            input,
        },
        None,
    )));
    tokio::select! {
        event = native_rx.recv() => assert!(matches!(event, Some(NativeEvent::Claimed))),
        result = park.as_mut().unwrap().as_mut() => match result {
            Ok(InteractivePark::Parked) => panic!("activation parked before native claim"),
            Ok(InteractivePark::Cancelled(request)) => panic!("activation cancelled {request:?} before native claim"),
            Err(error) => panic!("activation failed before native claim: {error:?}"),
        },
    }
    assert_eq!(
        fixture
            .environment
            .requests
            .begin_reply(context.actor, request_id),
        Err(crate::ReplyError::UpdatePending)
    );
    fixture
        .environment
        .requests
        .cancel_request(
            requester,
            request_id,
            crate::CancellationReason::RequesterCancelled,
        )
        .unwrap();
    assert_eq!(
        fixture
            .environment
            .requests
            .begin_cancellation_acknowledgement(context.actor, request_id),
        Err(crate::ReplyError::UpdatePending)
    );
    if drop_waiter {
        drop(park.take());
    }
    release_tx.send(()).unwrap();
    let NativeEvent::Settled(commit) = native_rx.recv().await.unwrap() else {
        panic!("expected native settlement");
    };
    let visible = matches!(failure, NativeFailure::None);
    let mut cancellation_claim = None;
    match failure {
        NativeFailure::None => assert!(matches!(
            (&commit, durable),
            (ObservedCommit::Durable, true) | (ObservedCommit::Ephemeral, false)
        )),
        NativeFailure::StatementRefusal => {
            assert!(matches!(commit, ObservedCommit::Refused))
        }
        NativeFailure::CommitError => {
            let ObservedCommit::RecoveryRequired = &commit else {
                panic!("expected held run fence: {commit:?}");
            };
            assert!(!owner
                .native_readiness()
                .unwrap()
                .check_ready_async()
                .await
                .is_ok());
            assert!(fixture
                .kernel
                .lifecycle()
                .public_owner(Some(owner.clone()), false)
                .await
                .is_err());
            assert_eq!(
                fixture
                    .environment
                    .requests
                    .begin_cancellation_acknowledgement(context.actor, request_id),
                Err(crate::ReplyError::UpdatePending)
            );
        }
    }
    if !matches!(failure, NativeFailure::CommitError) {
        cancellation_claim = Some(
            fixture
                .environment
                .requests
                .begin_cancellation_acknowledgement(context.actor, request_id)
                .unwrap(),
        );
    }
    release_tx.send(()).unwrap();
    if let Some(park) = park.take() {
        assert!(
            matches!(park.await.unwrap(), InteractivePark::Cancelled(actual) if actual == request_id)
        );
    }
    drop(park);
    if let Some(claim) = cancellation_claim {
        fixture
            .environment
            .requests
            .finish_cancellation_acknowledgement(claim);
    }
    if matches!(failure, NativeFailure::CommitError) {
        assert_eq!(
            fixture
                .environment
                .requests
                .begin_cancellation_acknowledgement(context.actor, request_id),
            Err(crate::ReplyError::UpdatePending)
        );
        let error = fixture
            .environment
            .runner
            .begin_activation_private_execution(
                context.clone(),
                owner.clone(),
                tidepool_runtime::session::PublicationDecision::new(),
                None,
                crate::RetainedActorExit::new(),
            )
            .await
            .err()
            .expect("fenced native graph refuses private execution");
        assert!(matches!(
            error,
            ResidentActorWorkbenchError::Resident(ResidentError::Session(
                tidepool_runtime::session::SessionError::RecoveryStore(_)
            ))
        ));
        assert!(!owner
            .native_readiness()
            .unwrap()
            .check_ready_async()
            .await
            .is_ok());
        let run = recovery.as_ref().unwrap();
        assert!(run.store.is_recovery_required());
        let reopened = run.reopen();
        assert!(!reopened.store.is_recovery_required());
        assert_eq!(
            reopened.public_owner(durable_owner.as_ref().unwrap()),
            original_manifest.clone().unwrap()
        );
        assert!(
            !owner
                .native_readiness()
                .unwrap()
                .check_ready_async()
                .await
                .is_ok(),
            "authenticated reopen cannot revive an old admission"
        );
        assert_eq!(
            fixture
                .environment
                .requests
                .begin_cancellation_acknowledgement(context.actor, request_id),
            Err(crate::ReplyError::UpdatePending),
            "reopening storage cannot resolve the old publication claim"
        );
    }
    // Acquire the actual next native owner entry; waiter delivery was optional.
    if !matches!(failure, NativeFailure::CommitError) {
        let (private, _private_cleanup) = fixture
            .environment
            .runner
            .begin_activation_private_execution(
                context.clone(),
                owner.clone(),
                tidepool_runtime::session::PublicationDecision::new(),
                None,
                crate::RetainedActorExit::new(),
            )
            .await
            .unwrap();
        drop(private);
    }
    let mut receipt = machines
        .checkout_run(context.placement.session)
        .unwrap()
        .detach();
    let resident = receipt.machine();
    resident.value_handle_count();
    let current = resident
        .public_visibility_snapshot_in(context.placement.lexical_scope)
        .unwrap();
    assert_eq!(
        resident
            .current_binding_in(context.placement.lexical_scope, "sessionInput")
            .is_some(),
        visible
    );
    if visible {
        assert_ne!(current, original_public);
    } else {
        assert_visibility_unchanged(&current, &original_public);
    }
    if let Some(original) = original_manifest {
        if visible {
            assert_ne!(
                recovery
                    .as_ref()
                    .unwrap()
                    .public_owner(durable_owner.as_ref().unwrap()),
                original
            );
        } else {
            assert_eq!(
                recovery
                    .as_ref()
                    .unwrap()
                    .public_owner(durable_owner.as_ref().unwrap()),
                original
            );
        }
    }
    assert!(fixture.deployments.try_recv().is_err());
    assert!(behavior.outstanding_interactive.is_none());
    assert!(behavior.assignment_base.is_none());
    assert!(matches!(behavior.standing, ResidentStanding::Boot));
    resident.close_realm(context.placement.resource_scope);
    let holes = resident
        .parked_holes()
        .into_iter()
        .map(str::to_owned)
        .collect();
    receipt.restore_suspended(holes);
    fixture.finish().await;
}

fn registered_public_visibility(
    machines: &ActorMachineRegistry<frunk::HNil, tidepool_mcp::CapturedOutput>,
    context: &ActorSessionContext,
) -> tidepool_runtime::session::PublicVisibilitySnapshot {
    let mut receipt = machines
        .checkout_run(context.placement.session)
        .unwrap()
        .detach();
    let resident = receipt.machine();
    let snapshot = resident
        .public_visibility_snapshot_in(context.placement.lexical_scope)
        .unwrap();
    let holes = resident
        .parked_holes()
        .into_iter()
        .map(str::to_owned)
        .collect();
    receipt.restore_suspended(holes);
    snapshot
}

// Compare every exact field while keeping failure output independent of graph size.
fn assert_visibility_payload_unchanged(
    actual: &tidepool_runtime::session::PublicVisibilitySnapshot,
    expected: &tidepool_runtime::session::PublicVisibilitySnapshot,
) {
    // This exhaustive shape makes added visibility facts require an explicit oracle.
    let tidepool_runtime::session::PublicVisibilitySnapshot {
        scope: _,
        epoch: _,
        declaration_tip: _,
        machine_incarnation: _,
        bindings: _,
        source_instances: _,
        source_selection: _,
    } = actual;
    assert_eq!(actual.scope, expected.scope, "public scope changed");
    assert_eq!(
        actual.declaration_tip, expected.declaration_tip,
        "public declaration tip changed"
    );
    assert_eq!(
        actual.machine_incarnation, expected.machine_incarnation,
        "public machine changed"
    );
    assert!(
        actual.bindings == expected.bindings,
        "public bindings changed (actual {}, expected {})",
        actual.bindings.len(),
        expected.bindings.len()
    );
    assert!(
        actual.source_instances == expected.source_instances,
        "public source instances changed (actual {}, expected {})",
        actual.source_instances.len(),
        expected.source_instances.len()
    );
    assert!(
        actual.source_selection == expected.source_selection,
        "exact public source selection changed"
    );
}

fn assert_visibility_unchanged(
    actual: &tidepool_runtime::session::PublicVisibilitySnapshot,
    expected: &tidepool_runtime::session::PublicVisibilitySnapshot,
) {
    assert_eq!(
        actual.epoch, expected.epoch,
        "public visibility epoch changed"
    );
    assert_visibility_payload_unchanged(actual, expected);
    assert!(actual == expected, "exact public visibility changed");
}
