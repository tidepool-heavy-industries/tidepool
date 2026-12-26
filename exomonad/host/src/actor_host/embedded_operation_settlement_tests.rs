use super::*;
use crate::actor_host::embedded_harness::{
    original_operation, EmbeddedActorControl, EmbeddedRoundControl,
};
use exomonad_actor::{
    ActorRef, ActorTerminal, KernelBehavior, KernelBehaviorError, KernelContext,
    KernelInvocationFailure, KernelStep, MailboxValue,
};
use futures_util::future::BoxFuture;
use harness::{
    embedding::{AdmissionGuard, EmbeddedError, HostActor, HostIdentity, ToolSurface},
    model::{AgentPath, CallId, ConversationIdentity, OperationId, RequestId},
    store::Store,
};

// These admission tests have no machine or execution authority. A real actor
// supplies the mailbox/lifecycle owner; reaching its native workbench is a bug.
struct AdmissionSentinel;
impl AdmissionSentinel {
    fn workbench<'a>(
        &'a mut self,
        _: &'a KernelContext,
        _: exomonad_actor::ActorWorkbenchInvocation,
        _: Option<Arc<exomonad_actor::WorkbenchExecutionControl>>,
    ) -> BoxFuture<
        'a,
        Result<KernelStep<tidepool_runtime::session::WorkbenchResponse>, KernelInvocationFailure>,
    > {
        panic!("no native workbench admitted")
    }
}

impl KernelBehavior for AdmissionSentinel {
    fn start<'a>(
        &'a mut self,
        _: &'a KernelContext,
    ) -> BoxFuture<'a, Result<KernelStep<()>, KernelBehaviorError>> {
        Box::pin(async { Ok(KernelStep::Continue(())) })
    }
    fn cast<'a>(
        &'a mut self,
        _: &'a KernelContext,
        _: ActorRef,
        _: MailboxValue,
    ) -> BoxFuture<'a, Result<KernelStep<()>, KernelBehaviorError>> {
        panic!("no mailbox effects admitted")
    }
    fn call<'a>(
        &'a mut self,
        _: &'a KernelContext,
        _: ActorRef,
        _: exomonad_actor::CallAncestry,
        _: MailboxValue,
    ) -> BoxFuture<'a, Result<KernelStep<MailboxValue>, KernelBehaviorError>> {
        panic!("no mailbox effects admitted")
    }
    fn tool<'a>(
        &'a mut self,
        _: &'a KernelContext,
        _: ToolInvocation,
        _: Option<Arc<dyn HostedCheckpointCapture>>,
    ) -> BoxFuture<'a, Result<KernelStep<Value>, KernelInvocationFailure>> {
        panic!("no native tool admitted")
    }
    fn dispatch_workbench(
        &mut self,
        _context: &KernelContext,
        invocation: exomonad_actor::ActorWorkbenchInvocation,
        control: Option<Arc<exomonad_actor::WorkbenchExecutionControl>>,
    ) -> exomonad_actor::WorkbenchDispatch<Self> {
        exomonad_actor::WorkbenchDispatch::Sequential {
            invocation,
            control,
            executor: |mut behavior, context, invocation, control| {
                Box::pin(async move {
                    let result = behavior.workbench(&context, invocation, control).await;
                    (
                        behavior,
                        exomonad_actor::OwnedActorCompletion::new(move |_| result),
                    )
                })
            },
        }
    }
    fn external_application_failed<'a>(
        &'a mut self,
        _: &'a KernelContext,
        _: exomonad_actor::ExternalApplicationFailure,
    ) -> BoxFuture<'a, exomonad_actor::ExternalFailureDisposition> {
        panic!("no external application admitted")
    }
    fn shutdown<'a>(
        &'a mut self,
        _: &'a KernelContext,
        _: &'a ActorTerminal,
    ) -> BoxFuture<'a, Result<(), KernelBehaviorError>> {
        Box::pin(async { Ok(()) })
    }
    fn stopped<'a>(&'a mut self, _: &'a KernelContext, _: &'a ActorTerminal) -> BoxFuture<'a, ()> {
        Box::pin(async {})
    }
    fn child_exited(&mut self, _: exomonad_actor::ChildExitNotice) {
        panic!("no children admitted")
    }
}

// Keep the same actor boundary as production, with the extra observations
// needed to check cleanup after a refusal.
trait AdmissionActor: EmbeddedActorControl {
    fn terminal(&self) -> &exomonad_actor::RetainedActorExit;
    fn shutdown_with_cleanup(
        &self,
        terminal: ActorTerminal,
    ) -> BoxFuture<'_, Result<exomonad_actor::ResidentShutdown, KernelInvocationFailure>>;
}

impl AdmissionActor for exomonad_actor::LocalActorRef {
    fn terminal(&self) -> &exomonad_actor::RetainedActorExit {
        Self::terminal(self)
    }

    fn shutdown_with_cleanup(
        &self,
        terminal: ActorTerminal,
    ) -> BoxFuture<'_, Result<exomonad_actor::ResidentShutdown, KernelInvocationFailure>> {
        Box::pin(Self::shutdown_with_cleanup(self, terminal))
    }
}

// A component host for schema refusal and mailbox lifecycle tests. Its real
// LocalActor lease and installed policy own admission and acknowledgement;
// it has no resident machine, provider attachment, or native readiness proof.
struct AdmissionHost {
    identity: HostIdentity,
    actor: Arc<dyn AdmissionActor>,
    installation: Arc<EmbeddedPolicyInstallation>,
    wakes: tokio::sync::mpsc::UnboundedSender<harness::mailbox::DurableMailboxWake>,
    round_control: Arc<EmbeddedRoundControl>,
    fixed_surface: Option<Arc<ToolSurface>>,
}

struct SentinelAdmission {
    _lease: exomonad_actor::ActorAdmissionLease,
}
impl AdmissionGuard for SentinelAdmission {}

#[async_trait::async_trait]
impl HostActor for AdmissionHost {
    fn tool_encoding_profile(&self) -> Option<harness::transport::ToolEncodingProfile> {
        Some(harness::transport::ToolEncodingProfile::FunctionResults)
    }

    fn identity(&self) -> &HostIdentity {
        &self.identity
    }
    fn active_round(&self) -> Option<harness::embedding::EmbeddedRoundId> {
        self.round_control.active_round()
    }
    async fn admit(&self) -> Result<Box<dyn AdmissionGuard>, EmbeddedError> {
        self.actor
            .admit_transaction()
            .await
            .map(|lease| Box::new(SentinelAdmission { _lease: lease }) as Box<dyn AdmissionGuard>)
            .map_err(crate::actor_host::embedded_harness::embedded_admission_error)
    }
    async fn tool_surface(&self) -> Result<Arc<ToolSurface>, EmbeddedError> {
        let _admission = self.admit().await?;
        if let Some(surface) = &self.fixed_surface {
            return Ok(surface.clone());
        }
        let snapshot = Arc::new(
            self.installation
                .request_snapshot()
                .map_err(|error| EmbeddedError::Surface(error.to_string()))?,
        );
        Ok(Arc::new(ToolSurface::from_manifest(
            "admission-sentinel".into(),
            snapshot.manifest(),
            Arc::new(SchemaAdmissionDispatcher {
                identity: self.identity.clone(),
                snapshot,
            }),
        )?))
    }
    async fn wake(&self, envelope_id: i64) -> Result<(), String> {
        self.wakes
            .send(harness::mailbox::DurableMailboxWake { envelope_id })
            .map_err(|error| error.to_string())
    }
    async fn control(
        &self,
        _: harness::embedding::HostControl,
    ) -> Result<Value, harness::embedding::HostControlError> {
        panic!("schema admission tests do not request host control")
    }
    async fn output_committed(&self, operation: &OperationId) -> Result<(), String> {
        self.installation
            .complete(exomonad_actor::ContextCheckpointBoundary::Hosted(
                original_operation(&self.identity, operation)?,
            ))
            .await
            .map(|_| ())
            .map_err(|error| error.to_string())
    }
    async fn output_aborted(&self, operation: &OperationId) -> Result<(), String> {
        self.installation
            .abort(exomonad_actor::ContextCheckpointBoundary::Hosted(
                original_operation(&self.identity, operation)?,
            ))
            .await
            .map(|_| ())
            .map_err(|error| error.to_string())
    }
}

struct SchemaAdmissionDispatcher {
    identity: HostIdentity,
    snapshot: Arc<EmbeddedPolicySnapshot>,
}

#[async_trait::async_trait]
impl harness::provider::Provider for SchemaAdmissionDispatcher {
    fn tools(&self) -> Vec<Value> {
        self.snapshot.tools().to_vec()
    }
    async fn call(&self, _: &str, _: Value) -> Result<Value, harness::provider::ProviderError> {
        panic!("schema admission dispatch requires an issued operation")
    }
    async fn complete_call(
        &self,
        name: &str,
        input: harness::item::ToolInput,
        context: harness::provider::CallContext,
    ) -> harness::provider::ProviderCompletion {
        let arguments = match input {
            harness::item::ToolInput::Function(arguments) => ToolArguments::Structured(arguments),
            harness::item::ToolInput::InvalidFunction { arguments, .. } => {
                ToolArguments::InvalidFunction(arguments)
            }
            harness::item::ToolInput::Custom(_) => {
                panic!("function contract admitted a custom call")
            }
        };
        let result = self.dispatch_arguments(name, arguments, context).await;
        harness::provider::ProviderCompletion::unedited(
            result.map_err(harness::provider::ProviderError::into_tool_failure),
        )
    }
}

impl SchemaAdmissionDispatcher {
    async fn dispatch_arguments(
        &self,
        name: &str,
        arguments: ToolArguments,
        context: harness::provider::CallContext,
    ) -> Result<Value, harness::provider::ProviderError> {
        let operation = context.operation.as_ref().expect("Engine-issued operation");
        let original = original_operation(&self.identity, operation)
            .expect("operation belongs to the component host");
        self.snapshot
            .dispatch(
                name.into(),
                arguments,
                ToolInvocationContext {
                    origin: exomonad_tool::ToolInvocationOrigin::Model(original),
                    call_id: operation.call.0.clone(),
                    namespace: None,
                },
                None,
                None,
            )
            .await
            .map_err(|error| harness::provider::ProviderError::Tool(error.to_string().into()))
    }
}

fn operation(actor: ActorRef, call: &str) -> (HostIdentity, OperationId, ToolInvocationContext) {
    let identity = HostIdentity {
        run: "admission".into(),
        actor: AgentPath("/root".into()),
        incarnation: actor.incarnation.0.to_string(),
    };
    let operation = OperationId {
        origin: ConversationIdentity::Embedded {
            run: identity.run.clone(),
            actor: identity.actor.clone(),
            incarnation: identity.incarnation.clone(),
        },
        request: RequestId("request".into()),
        call: CallId(call.into()),
    };
    let invocation = ToolInvocationContext {
        origin: exomonad_tool::ToolInvocationOrigin::Model(exomonad_tool::OriginalOperation {
            origin: exomonad_tool::ConversationOrigin::Embedded {
                run: identity.run.clone(),
                actor: identity.actor.0.clone(),
                incarnation: identity.incarnation.clone(),
            },
            request_id: "request".into(),
            call_id: call.into(),
        }),
        call_id: call.into(),
        namespace: None,
    };
    (identity, operation, invocation)
}

#[tokio::test]
async fn sealed_and_retired_mailboxes_keep_no_admission_acknowledgement() {
    let (actor, task) = exomonad_actor::spawn_local_actor(None, AdmissionSentinel)
        .await
        .unwrap();
    let policy: Arc<dyn ResidentToolEndpoint> = Arc::new(
        exomonad_actor::ResidentInteractivePolicy::local(actor.clone()),
    );
    let installation = Arc::new(EmbeddedPolicyInstallation::new(
        actor.identity(),
        policy.clone(),
    ));
    let projection = project_tools(policy.tools()).unwrap();
    let snapshot = EmbeddedPolicySnapshot {
        request_activation: None,
        actor: actor.identity(),
        policy: policy.clone(),
        manifest: projection.manifest,
        schemas: projection.schemas,
    };
    let (identity, _, _) = operation(actor.identity(), "sealed");
    let (wakes, _receiver) = tokio::sync::mpsc::unbounded_channel();
    let host = AdmissionHost {
        identity,
        actor: Arc::new(actor.clone()),
        installation,
        wakes,
        round_control: Arc::new(EmbeddedRoundControl::default()),
        fixed_surface: None,
    };
    actor.seal_hosted_work().await.unwrap();
    let (_, sealed, invocation) = operation(actor.identity(), "sealed");
    assert!(matches!(
        snapshot
            .dispatch(
                "status".into(),
                ToolArguments::Structured(json!({})),
                invocation,
                None,
                None
            )
            .await,
        Err(ResidentToolError::Invocation(
            KernelInvocationFailure::Rejected { .. }
        ))
    ));
    host.output_committed(&sealed).await.unwrap();
    actor
        .shutdown(ActorTerminal {
            kind: exomonad_actor::ActorExitKind::Cancelled,
            summary: "retire before next admission".into(),
            diagnostic: None,
        })
        .await
        .unwrap();
    task.await.unwrap();
    let (_, retired, invocation) = operation(actor.identity(), "retired");
    assert!(matches!(
        snapshot
            .dispatch(
                "status".into(),
                ToolArguments::Structured(json!({})),
                invocation,
                None,
                None
            )
            .await,
        Err(ResidentToolError::Invocation(
            KernelInvocationFailure::Rejected { .. }
        ))
    ));
    host.output_committed(&retired).await.unwrap();
    host.output_aborted(&retired).await.unwrap();
}

struct Offline;
impl harness::transport::Auth for Offline {
    fn admission(
        &self,
    ) -> Result<harness::transport::NativeTransportAdmission, harness::transport::TransportError>
    {
        Err(harness::transport::TransportError::InvalidAdmission)
    }

    fn access(&self) -> Result<String, harness::transport::TransportError> {
        panic!("the deterministic transport must not request credentials")
    }
}

// Immutable schema declarations need no compiled installation for a refused
// input. Valid dispatch is forbidden: only the actual native client's
// NotAdmitted issuance and acknowledgement are exercised by this fixture.
#[derive(Clone)]
struct ValidationOnlyEndpoint(Arc<dyn ResidentToolEndpoint>);
impl ResidentToolEndpoint for ValidationOnlyEndpoint {
    fn snapshot_for_request(&self) -> Result<Arc<dyn ResidentToolEndpoint>, ResidentToolError> {
        Ok(Arc::new(self.clone()))
    }
    fn tools(&self) -> &[HostedTool] {
        self.0.tools()
    }
    fn instructions(&self) -> Option<&str> {
        None
    }
    fn dispatch_boxed(&self, _: ToolInvocation) -> exomonad_actor::ResidentToolDispatchFuture {
        panic!("the schema-only fixture must not admit valid input")
    }
    fn dispatch_validated_with_context_boxed(
        &self,
        invocation: ToolInvocation,
        arguments: Result<ToolArguments, ResidentToolError>,
        capture: Option<Arc<dyn HostedCheckpointCapture>>,
        context: Option<Arc<dyn exomonad_actor::HostedContextBinding>>,
    ) -> exomonad_actor::ResidentToolDispatchFuture {
        assert!(matches!(
            &arguments,
            Err(ResidentToolError::InvalidInvocation(_))
        ));
        self.0
            .dispatch_validated_with_context_boxed(invocation, arguments, capture, context)
    }
    fn retained_operation(
        &self,
        invocation: ToolInvocationContext,
    ) -> Result<exomonad_actor::HostedOperationSettlement, ResidentToolError> {
        self.0.retained_operation(invocation)
    }
    fn complete_boxed(
        &self,
        boundary: exomonad_actor::ContextCheckpointBoundary,
    ) -> ResidentToolFuture {
        self.0.complete_boxed(boundary)
    }
    fn abort_boxed(
        &self,
        boundary: exomonad_actor::ContextCheckpointBoundary,
    ) -> ResidentToolFuture {
        self.0.abort_boxed(boundary)
    }
}

#[derive(Clone)]
struct SchemaRefusalTransport {
    close_before_delivery: Option<Arc<dyn AdmissionActor>>,
    close_timing: NativeCloseTiming,
    calls: Arc<std::sync::atomic::AtomicUsize>,
    successor: tokio::sync::mpsc::UnboundedSender<RequestId>,
    refusal: RefusalInput,
}

fn schema_refusal_parameters() -> Value {
    json!({
        "type":"object","properties":{"choice":{"anyOf":[
            {"type":"object","properties":{"value":{"type":"string"}},"required":[]},
            {"type":"object","properties":{"value":{"type":["string","null"]}},"required":["value"]}
        ]}},"required":["choice"]
    })
}

fn schema_refusal_input() -> Value {
    json!({"choice":{"value":null}})
}

#[async_trait::async_trait]
impl harness::engine::ResponsesTransport for SchemaRefusalTransport {
    fn response_contract(
        &self,
    ) -> Result<
        (
            harness::transport::ResponsesRoute,
            harness::transport::ResponsesProtocol,
        ),
        harness::transport::TransportError,
    > {
        Ok((
            harness::transport::ResponsesRoute::ChatGptPlan,
            harness::transport::ResponsesProtocol::Standard,
        ))
    }

    async fn create(
        &self,
        _: harness::transport::PreparedProviderRequest,
    ) -> Result<harness::transport::ResponsesTurn, harness::transport::TransportError> {
        panic!("the Engine must issue the exact durable request identity")
    }

    async fn create_streaming(
        &self,
        prepared: harness::transport::PreparedProviderRequest,
        sink: tokio::sync::mpsc::Sender<harness::transport::sse::StreamEvent>,
    ) -> Result<harness::transport::ResponsesTurn, harness::transport::TransportError> {
        let request = prepared.request_id();
        match self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst) {
            0 => {
                if let Some(actor) = &self.close_before_delivery {
                    actor
                        .shutdown(ActorTerminal {
                            kind: exomonad_actor::ActorExitKind::Cancelled,
                            summary: "close before delivering the pinned call".into(),
                            diagnostic: None,
                        })
                        .await
                        .unwrap();
                }
                let turn = harness::transport::ResponsesTurn {
                    response_id: "schema-refusal".into(),
                    items: vec![self.refusal.item()],
                    usage: Default::default(),
                };
                let mut assembly = harness::transport::sse::ResponseAssembly::default();
                for (index, item) in turn.items.iter().enumerate() {
                    let event = assembly.accept(
                        &serde_json::json!({
                            "type": "response.output_item.done", "output_index": index, "item": item,
                        }).to_string(),
                    )?.expect("indexed done item emits its completed event");
                    sink.send(event).await.unwrap();
                }
                Ok(turn)
            }
            1 => {
                assert_eq!(self.close_timing, NativeCloseTiming::DuringSuccessor);
                self.successor.send(request.clone()).unwrap();
                // The successor has pinned its surface and reached transport;
                // only its owning Engine cancellation may stop this request.
                std::future::pending().await
            }
            count => panic!("unexpected provider request {count}"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NativeCloseTiming {
    BeforeCallDelivery,
    AfterAcknowledgement,
    DuringSuccessor,
}

// Retain the real policy acknowledgement before mailbox closure. This supplies
// no native execution proof; the generic actor's realm cleanup is unsupported.
struct AcknowledgedSchemaRefusal {
    close_timing: NativeCloseTiming,
    inner: Arc<AdmissionHost>,
    policy: Arc<dyn ResidentToolEndpoint>,
    store: Arc<Store>,
    retained: std::sync::Mutex<
        Option<(
            OperationId,
            harness::store::RecordedToolOutput,
            Vec<harness::store::Claim>,
        )>,
    >,
}

#[async_trait::async_trait]
impl HostActor for AcknowledgedSchemaRefusal {
    fn tool_encoding_profile(&self) -> Option<harness::transport::ToolEncodingProfile> {
        Some(harness::transport::ToolEncodingProfile::FunctionResults)
    }

    fn identity(&self) -> &HostIdentity {
        self.inner.identity()
    }
    async fn admit(
        &self,
    ) -> Result<Box<dyn harness::embedding::AdmissionGuard>, harness::embedding::EmbeddedError>
    {
        self.inner.admit().await
    }
    async fn tool_surface(
        &self,
    ) -> Result<Arc<harness::embedding::ToolSurface>, harness::embedding::EmbeddedError> {
        self.inner.tool_surface().await
    }
    async fn wake(&self, envelope_id: i64) -> Result<(), String> {
        self.inner.wake(envelope_id).await
    }
    async fn control(
        &self,
        control: harness::embedding::HostControl,
    ) -> Result<Value, harness::embedding::HostControlError> {
        self.inner.control(control).await
    }
    async fn output_committed(&self, operation: &OperationId) -> Result<(), String> {
        self.inner.output_committed(operation).await?;
        assert!(
            self.inner.actor.terminal().get().is_none(),
            "argument refusal killed actor"
        );
        drop(
            self.inner
                .actor
                .admit_transaction()
                .await
                .map_err(|error| error.to_string())?,
        );
        let invocation = ToolInvocationContext {
            origin: exomonad_tool::ToolInvocationOrigin::Model(exomonad_tool::OriginalOperation {
                origin: exomonad_tool::ConversationOrigin::Embedded {
                    run: self.identity().run.clone(),
                    actor: self.identity().actor.0.clone(),
                    incarnation: self.identity().incarnation.clone(),
                },
                request_id: operation.request.0.clone(),
                call_id: operation.call.0.clone(),
            }),
            call_id: operation.call.0.clone(),
            namespace: None,
        };
        assert!(matches!(
            self.policy
                .retained_operation(invocation)
                .unwrap()
                .finalization(),
            exomonad_actor::HostedOperationFinalization::Settled(Ok(
                exomonad_actor::ProviderFinalizationKind::NotAdmitted
            ))
        ));
        let output = self
            .store
            .replay_tool_output_operation(operation)
            .unwrap()
            .unwrap();
        assert!(matches!(
            output.terminal,
            harness::store::TerminalOutcome::Failure(_)
        ));
        let claims = self.store.claims_for_operation(operation).unwrap();
        assert_eq!(claims.len(), 1);
        assert_eq!(claims[0].state, harness::store::ClaimState::Settled);
        assert!(self
            .retained
            .lock()
            .unwrap()
            .replace((operation.clone(), output, claims))
            .is_none());
        if self.close_timing == NativeCloseTiming::AfterAcknowledgement {
            self.close_native_actor().await;
        }
        Ok(())
    }
    async fn output_aborted(&self, operation: &OperationId) -> Result<(), String> {
        self.inner.output_aborted(operation).await
    }
}

impl AcknowledgedSchemaRefusal {
    async fn close_native_actor(&self) {
        let stopped = self
            .inner
            .actor
            .shutdown_with_cleanup(ActorTerminal {
                kind: exomonad_actor::ActorExitKind::Cancelled,
                summary: "close after acknowledged schema refusal".into(),
                diagnostic: None,
            })
            .await
            .unwrap();
        // This real generic actor owns its hook and children, but no resident
        // realm. Preserve Unsupported rather than certifying native resources.
        assert_eq!(stopped.cleanup.actor(), self.inner.actor.identity());
        assert_eq!(
            stopped.cleanup.hook(),
            &exomonad_actor::CleanupComponentOutcome::Confirmed
        );
        assert_eq!(
            stopped.cleanup.children(),
            &exomonad_actor::CleanupComponentOutcome::Confirmed
        );
        assert_eq!(
            stopped.cleanup.realm(),
            &exomonad_actor::CleanupComponentOutcome::Unsupported
        );
        assert!(!stopped.cleanup.is_confirmed(), "{stopped:?}");
        assert_eq!(
            stopped.terminal.kind,
            exomonad_actor::ActorExitKind::Cancelled
        );
        assert_eq!(
            self.inner.actor.terminal().cleanup().as_ref(),
            Some(&stopped.cleanup)
        );
        assert_eq!(
            self.inner.actor.terminal().get().as_ref(),
            Some(&stopped.terminal)
        );
    }
}

#[tokio::test]
async fn native_close_after_surface_pin_refuses_call_before_dispatch() {
    refusal_then_native_close(
        NativeCloseTiming::BeforeCallDelivery,
        RefusalInput::ValidNotebook,
    )
    .await;
}

#[tokio::test]
async fn acknowledged_schema_refusal_then_closed_admission_cancels_successor_without_signal() {
    schema_refusal_then_native_close(NativeCloseTiming::AfterAcknowledgement).await;
}

#[tokio::test]
async fn acknowledged_schema_refusal_then_native_close_cancels_only_the_successor_request() {
    schema_refusal_then_native_close(NativeCloseTiming::DuringSuccessor).await;
}

async fn schema_refusal_then_native_close(close_timing: NativeCloseTiming) {
    refusal_then_native_close(close_timing, RefusalInput::AmbiguousSchema).await;
}

#[derive(Clone, Copy, Debug)]
enum RefusalInput {
    ValidNotebook,
    AmbiguousSchema,
    Missing,
    InvalidJson,
    NonObject,
    MissingSource,
    WrongSource,
}

impl RefusalInput {
    fn item(self) -> harness::item::Item {
        let mut item = json!({"type":"function_call", "call_id":"schema", "name":"lookup"});
        match self {
            Self::AmbiguousSchema => {
                item["arguments"] = json!(serde_json::to_string(&schema_refusal_input()).unwrap())
            }
            Self::ValidNotebook => {
                item["name"] = json!("notebook");
                item["arguments"] = json!("{\"source\":\"pure ()\"}");
            }
            Self::Missing => {}
            Self::InvalidJson => item["arguments"] = json!("{"),
            Self::NonObject => item["arguments"] = json!("17"),
            Self::MissingSource => {
                item["name"] = json!("notebook");
                item["arguments"] = json!("{}");
            }
            Self::WrongSource => {
                item["name"] = json!("notebook");
                item["arguments"] = json!("{\"source\":42}");
            }
        }
        harness::item::Item(item)
    }
}

#[tokio::test]
async fn malformed_function_arguments_settle_owned_refusals_and_leave_actor_alive() {
    for refusal in [
        RefusalInput::Missing,
        RefusalInput::InvalidJson,
        RefusalInput::NonObject,
        RefusalInput::MissingSource,
        RefusalInput::WrongSource,
    ] {
        refusal_then_native_close(NativeCloseTiming::DuringSuccessor, refusal).await;
    }
}

async fn refusal_then_native_close(close_timing: NativeCloseTiming, refusal: RefusalInput) {
    // The schema decoder projects optional nulls; overlapping alternatives
    // must refuse this ambiguous input before native argument admission.
    let schema = harness::finalize::FunctionToolSchema::new(schema_refusal_parameters()).unwrap();
    assert!(matches!(
        schema.decode_arguments(schema_refusal_input()),
        Err(harness::finalize::SchemaError::AmbiguousArguments(_))
    ));
    let (actor, task) = exomonad_actor::spawn_local_actor(None, AdmissionSentinel)
        .await
        .unwrap();
    let tools = vec![
        HostedTool::Text(exomonad_tool::TextToolDeclaration {
            name: "notebook".into(),
            description: "Haskell input".into(),
            input_field: "source".into(),
            schedule: exomonad_tool::ToolScheduling::Concurrent,
            implementation: exomonad_tool::ToolImplementation::HaskellCell,
            effect_keys: Vec::new(),
        }),
        HostedTool::Function(exomonad_tool::ToolDeclaration {
            schedule: exomonad_tool::ToolScheduling::ContextOrdered,
            implementation: Default::default(),
            effect_keys: Vec::new(),
            name: "lookup".into(),
            description: "object input".into(),
            input_schema: schema_refusal_parameters(),
            output_schema: None,
            kind: exomonad_tool::ToolKind::Call,
        }),
    ];
    let native_policy: Arc<dyn ResidentToolEndpoint> = Arc::new(
        exomonad_actor::ResidentInteractivePolicy::local_with_tools(actor.clone(), tools),
    );
    assert!(native_policy.snapshot_for_request().is_err());
    let policy: Arc<dyn ResidentToolEndpoint> = Arc::new(ValidationOnlyEndpoint(native_policy));
    let installation = Arc::new(EmbeddedPolicyInstallation::new(
        actor.identity(),
        policy.clone(),
    ));
    let store = Arc::new(Store::memory().unwrap());
    let (identity, _, _) = operation(actor.identity(), "schema");
    let (wakes, incoming) = tokio::sync::mpsc::unbounded_channel();
    let round_control = Arc::new(EmbeddedRoundControl::default());
    let round = round_control.begin().unwrap();
    let host = Arc::new(AcknowledgedSchemaRefusal {
        close_timing,
        inner: Arc::new(AdmissionHost {
            identity,
            actor: Arc::new(actor.clone()),
            installation,
            wakes,
            round_control,
            fixed_surface: None,
        }),
        policy,
        store: store.clone(),
        retained: Default::default(),
    });
    let conversation = harness::embedding::Conversation::attach(store.clone(), host.clone(), None)
        .await
        .unwrap();
    host.inner.tool_surface().await.unwrap();
    let scheduler = Arc::new(harness::turn::JobScheduler::new(1).unwrap());
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let (successor, mut successors) = tokio::sync::mpsc::unbounded_channel();
    let engine = conversation
        .engine::<Offline, _>(
            SchemaRefusalTransport {
                close_before_delivery: (close_timing == NativeCloseTiming::BeforeCallDelivery)
                    .then(|| host.inner.actor.clone()),
                close_timing,
                calls: calls.clone(),
                successor,
                refusal,
            },
            scheduler.clone(),
            harness::engine::EngineConfig {
                instructions: "exercise actual schema refusal then permanent native closure".into(),
                tools: Vec::new(),
                model: "offline".into(),
                effort: harness::model::Effort::Low,
                session_id: "post-retirement".into(),
                agent: host.identity().actor.clone(),
            },
            std::num::NonZeroU64::new(1000).unwrap(),
        )
        .unwrap();
    let cancellation = round.cancellation();
    assert!(!*cancellation.borrow());
    let result = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        let run = engine.run_embedded(
            None,
            vec![harness::item::Item(
                json!({"type":"message","role":"user","content":"lookup"}),
            )],
            cancellation.clone(),
            incoming,
        );
        tokio::pin!(run);
        let successor = match close_timing {
            NativeCloseTiming::BeforeCallDelivery | NativeCloseTiming::AfterAcknowledgement => None,
            NativeCloseTiming::DuringSuccessor => {
                let successor = tokio::select! {
                    request = successors.recv() => request.unwrap(),
                    result = &mut run => panic!("Engine stopped before successor admission: {result:?}"),
                };
                let (operation, _, _) = host.retained.lock().unwrap().clone().unwrap();
                assert_ne!(successor, operation.request);
                assert_eq!(
                    store.request(&successor).unwrap().unwrap().parent,
                    Some(operation.request.clone())
                );
                assert_eq!(
                    store
                        .embedded_round_frontier(host.identity())
                        .unwrap()
                        .pending_head,
                    Some(successor.clone())
                );
                assert!(store.latest_tool_surface(&successor).unwrap().is_some());
                assert!(!*cancellation.borrow());
                host.close_native_actor().await;
                // Production's embedded driver forwards actor lifetime stop to this
                // exact round; native closure alone is not an Engine cancellation signal.
                round.cancel();
                Some(successor)
            }
        };
        let result = run.await;
        (successor, result)
    })
    .await
    .unwrap();
    let (successor, result) = result;
    let head = match result {
        Err(harness::engine::EngineError::Cancelled {
            head_request: Some(head),
        }) => head,
        result => panic!("expected typed successor cancellation, got {result:?}"),
    };
    match successor {
        Some(successor) => {
            assert_eq!(head, successor);
            assert!(*cancellation.borrow());
            assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 2);
        }
        None => {
            assert!(!*cancellation.borrow());
            assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
        }
    }
    if close_timing == NativeCloseTiming::BeforeCallDelivery {
        let issuer = store.request(&head).unwrap().unwrap().parent.unwrap();
        assert!(store.latest_tool_surface(&issuer).unwrap().is_some());
        let claims = store
            .claims_on_branch_lineage(&issuer, &host.identity().actor.0)
            .unwrap();
        assert_eq!(claims.len(), 1);
        let claim = &claims[0];
        assert_eq!(claim.operation.request, issuer);
        assert_eq!(claim.operation.call.0, "schema");
        assert_eq!(claim.state, harness::store::ClaimState::Settled);
        let output = store
            .replay_tool_output_operation(&claim.operation)
            .unwrap()
            .unwrap();
        let harness::store::TerminalOutcome::Failure(failure) = output.terminal else {
            panic!("expected pre-dispatch refusal");
        };
        assert!(
            failure.message().contains("host request admission closed"),
            "{failure:?}"
        );
        assert!(host.retained.lock().unwrap().is_none());
        let refusal = host
            .inner
            .output_committed(&claim.operation)
            .await
            .unwrap_err();
        assert!(refusal.contains("no issued native"), "{refusal}");
        task.await.unwrap();
        return;
    }
    let (operation, output, claims) = host.retained.lock().unwrap().clone().unwrap();
    assert_eq!(
        store.request(&head).unwrap().unwrap().parent,
        Some(operation.request.clone())
    );
    assert_eq!(
        store
            .replay_tool_output_operation(&operation)
            .unwrap()
            .unwrap(),
        output
    );
    assert_eq!(store.claims_for_operation(&operation).unwrap(), claims);
    assert!(store.pending_at(&operation.request).unwrap().is_empty());
    assert!(store.pending_at(&head).unwrap().is_empty());
    assert!(matches!(
        scheduler.output(&operation).await.unwrap(),
        Some(harness::turn::JobOutput::Completed(Err(_)))
    ));
    // The published terminal and physical executor stop precede this late admission.
    task.await.unwrap();
    let late_admission_refusal = actor.admit_transaction().await.err();
    let retained_terminal = actor.terminal().get();
    let lifecycle = actor.lifecycle().observation();
    assert!(matches!(
        late_admission_refusal,
        Some(exomonad_actor::KernelCallFailure::TargetExited(target))
            if target == actor.identity()
    ), "refusal={late_admission_refusal:?}; terminal={retained_terminal:?}; phase={:?}; owner_available={}; native={:?}; transactions={}; ingress={}",
        lifecycle.phase, lifecycle.owner_available, lifecycle.native_settlement,
        lifecycle.transactions, lifecycle.ingress);

    assert!(matches!(
        host.inner.tool_surface().await,
        Err(harness::embedding::EmbeddedError::AdmissionClosed)
    ));
    assert!(matches!(
        host.inner.admit().await,
        Err(harness::embedding::EmbeddedError::AdmissionClosed)
    ));
    // Engine reports the exact settled frontier; the outer driver owns its CAS.
    assert_eq!(store.embedded_agent_head(host.identity()).unwrap(), None);
    assert_eq!(
        store
            .embedded_round_frontier(host.identity())
            .unwrap()
            .pending_head,
        Some(head.clone())
    );
    assert!(store
        .settle_embedded_round(
            host.identity(),
            None,
            &head,
            harness::store::EmbeddedRoundOutcome::Cancelled
        )
        .unwrap());
    assert_eq!(
        store.embedded_agent_head(host.identity()).unwrap(),
        Some(head.clone())
    );
    assert_eq!(
        store
            .embedded_round_frontier(host.identity())
            .unwrap()
            .pending_head,
        None
    );
    assert_eq!(
        store
            .replay_tool_output_operation(&operation)
            .unwrap()
            .unwrap(),
        output
    );
    host.inner.output_committed(&operation).await.unwrap();
}

/// Component round evidence uses real LocalActor admission and the public
/// Conversation binding. No resident machine or workbench authority is issued.
pub(in crate::actor_host) struct AdmittedRoundFixture {
    pub(in crate::actor_host) conversation: harness::embedding::Conversation,
    actor: exomonad_actor::LocalActorRef,
    task: ComponentActorTask,
    _incoming: tokio::sync::mpsc::UnboundedReceiver<harness::mailbox::DurableMailboxWake>,
}
impl AdmittedRoundFixture {
    pub(in crate::actor_host) async fn finish(&mut self) {
        self.actor
            .shutdown(ActorTerminal {
                kind: exomonad_actor::ActorExitKind::Cancelled,
                summary: "round evidence fixture complete".into(),
                diagnostic: None,
            })
            .await
            .unwrap();
        if let Some(task) = self.task.0.as_mut() {
            task.await.unwrap();
        }
        self.task.0.take();
    }
}
struct ComponentActorTask(Option<tokio::task::JoinHandle<()>>);
impl Drop for ComponentActorTask {
    fn drop(&mut self) {
        if let Some(task) = &self.0 {
            task.abort();
        }
    }
}
pub(in crate::actor_host) async fn admitted_round_fixture(
    store: Arc<Store>,
    surface: Arc<ToolSurface>,
) -> AdmittedRoundFixture {
    let (actor, task) = exomonad_actor::spawn_local_actor(None, AdmissionSentinel)
        .await
        .unwrap();
    let task = ComponentActorTask(Some(task));
    let policy: Arc<dyn ResidentToolEndpoint> = Arc::new(
        exomonad_actor::ResidentInteractivePolicy::local(actor.clone()),
    );
    let installation = Arc::new(EmbeddedPolicyInstallation::new(actor.identity(), policy));
    let (identity, _, _) = operation(actor.identity(), "round-fixture");
    let (wakes, incoming) = tokio::sync::mpsc::unbounded_channel();
    let host = Arc::new(AdmissionHost {
        identity,
        actor: Arc::new(actor.clone()),
        installation,
        wakes,
        round_control: Arc::new(EmbeddedRoundControl::default()),
        fixed_surface: Some(surface),
    });
    let conversation = harness::embedding::Conversation::attach(store, host, None)
        .await
        .unwrap();
    AdmittedRoundFixture {
        conversation,
        actor,
        task,
        _incoming: incoming,
    }
}

mod installed_owner_tests {
    use super::*;

    #[tokio::test]
    async fn schema_argument_and_selected_tool_refusals_acknowledge_only_issued_operations() {
        let campaign = crate::actor_host::test_campaign::TestCampaign::start_with_shell().await;
        campaign
            .run_scenario(|campaign| {
                Box::pin(async move {
                    let actor = campaign.actor.clone();
                    let policy = campaign.root_installation.policy.clone();
                    let installation = Arc::new(EmbeddedPolicyInstallation::new(actor.identity(), policy.clone()));
                    let snapshot = installation.request_snapshot().expect("genuine installed shell snapshot");
                    let (identity, _, _) = operation(actor.identity(), "schema");
                    let (wakes, _receiver) = tokio::sync::mpsc::unbounded_channel();
                    let host = AdmissionHost {
                        identity,
                        actor: Arc::new(actor.clone()),
                        installation,
                        wakes,
                        round_control: Arc::new(EmbeddedRoundControl::default()),
                        fixed_surface: None,
                    };
                    for (call, name, arguments) in [
                        (
                            "schema",
                            "bash",
                            ToolArguments::Structured(json!("not an object")),
                        ),
                        (
                            "argument",
                            "bash",
                            ToolArguments::Raw("wrong kind".into()),
                        ),
                        (
                            "selected",
                            "unknown",
                            ToolArguments::Raw("unknown tool".into()),
                        ),
                    ] {
                        let (_, operation, invocation) = operation(actor.identity(), call);
                        let error = snapshot
                            .dispatch(name.into(), arguments, invocation.clone(), None, None)
                            .await
                            .expect_err("invalid input must not enter the installed handler");
                        let expected = match call {
                            "schema" => matches!(&error, ResidentToolError::InvalidInvocation(_)),
                            "argument" => matches!(&error,
                                ResidentToolError::Declaration(exomonad_tool::ToolDeclarationError::InvalidArguments { name }) if name == "bash"),
                            "selected" => matches!(&error, ResidentToolError::InvalidInvocation(_)),
                            _ => unreachable!(),
                        };
                        assert!(expected, "case {call}, tool {name}: {error:?}");
                        let owner = policy.retained_operation(invocation).unwrap();
                        assert!(matches!(
                            owner.finalization(),
                            exomonad_actor::HostedOperationFinalization::Settled(Ok(
                                exomonad_actor::ProviderFinalizationKind::NotAdmitted
                            ))
                        ));
                        host.output_committed(&operation).await.unwrap();
                        host.output_committed(&operation).await.unwrap();
                        host.output_aborted(&operation).await.unwrap();
                    }
                    let (_, unknown, _) = operation(actor.identity(), "never-issued");
                    assert!(host.output_committed(&unknown).await.is_err());
                })
            })
            .await;
    }
}
