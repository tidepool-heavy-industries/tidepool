//! Eight real captured child actors, sequential cells within each actor.

use super::warm_cell_performance::{
    require_owned_daemon, transaction_gc_diagnostic, ClientRequests, CompilerInvocation,
    DaemonTrace, HostedCampaign, MeasurementProfile, TimingFile, Workload,
};
use super::*;
use harness::model::{CallId, ConversationIdentity, OperationId, RequestId};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::time::Instant;
use tidepool_extract_cmd::{CompilerTransaction, CompilerTransactionClose, ExtractCmd};
use tracing_subscriber::prelude::*;

const ACTORS: usize = 8;
const PER_ACTOR: usize = 10;

#[derive(Clone, Copy)]
enum Schedule {
    Shared,
    Distinct,
}

impl Schedule {
    fn composition(self) -> &'static str {
        match self {
            Self::Shared => "engine-store-eight-actor",
            Self::Distinct => "engine-store-eight-actor-distinct",
        }
    }

    fn workloads(self) -> Vec<Workload> {
        match self {
            Self::Shared => {
                serde_json::from_str(include_str!("m1_warm_cell_workloads.json")).unwrap()
            }
            Self::Distinct => {
                // Each child binds the same name to a different value during
                // warmup. Every measured display must use its own binding.
                let cells: Vec<Workload> =
                    serde_json::from_str(include_str!("m1_distinct_actor_workloads.json")).unwrap();
                assert_eq!(cells.len(), ACTORS * (PER_ACTOR + 1));
                assert_eq!(
                    cells
                        .iter()
                        .map(|c| &c.source)
                        .collect::<HashSet<_>>()
                        .len(),
                    cells.len()
                );
                for wave in cells.chunks_exact(ACTORS) {
                    assert_eq!(
                        wave.iter()
                            .map(|c| &c.expected)
                            .collect::<HashSet<_>>()
                            .len(),
                        ACTORS
                    );
                }
                cells
            }
        }
    }
}

#[derive(Clone, Copy, serde::Serialize)]
#[serde(rename_all = "snake_case")]
enum Placement {
    Same,
    Switched,
    SharedWorker,
}

impl Placement {
    fn target(self, index: usize) -> (usize, usize) {
        match self {
            Self::Same | Self::Switched => (index, 0),
            Self::SharedWorker => (0, index),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Gate {
    Paused,
    Cell { actor: usize, sequence: usize },
    Reply,
}

struct ActorCell {
    actor: usize,
    sequence: usize,
    operation: OperationId,
    started: Instant,
}
struct Display {
    cell: ActorCell,
    response: Value,
    displayed: Instant,
    release: tokio::sync::oneshot::Sender<()>,
}
#[derive(Default)]
struct ChildState {
    ordinal: usize,
    next: usize,
    pending: Option<ActorCell>,
    reply: Option<OperationId>,
}
enum RootStep {
    Setup,
    AwaitSetup(OperationId),
    AwaitJoin(OperationId),
    Complete,
}
struct EightActorTransport {
    clients: ClientRequests,
    schedule: Schedule,
    workloads: Vec<Workload>,
    children: Mutex<HashMap<ConversationIdentity, ChildState>>,
    ready: watch::Sender<bool>,
    placement: Option<watch::Sender<Gate>>,
    root_step: Mutex<RootStep>,
    displays: mpsc::UnboundedSender<Display>,
    root_displays: mpsc::UnboundedSender<(OperationId, Value)>,
}

fn final_item(text: &str) -> harness::item::Item {
    harness::item::Item(
        json!({"type":"message","role":"assistant","phase":"final_answer","content":[{"type":"output_text","text":text}]}),
    )
}

fn display_response(request: &ResponsesRequest, call_id: &str) -> Value {
    request
        .input
        .iter()
        .find_map(|item| explicit_cell_display_response(item, call_id))
        .unwrap_or_else(|| panic!("missing published display for {call_id}"))
}

impl EightActorTransport {
    fn workload(&self, actor: usize, sequence: usize) -> &Workload {
        &self.workloads[match self.schedule {
            Schedule::Shared => sequence,
            Schedule::Distinct => sequence * ACTORS + actor,
        }]
    }

    async fn turn(&self, request_id: &RequestId, request: ResponsesRequest) -> ResponsesTurn {
        let (prefix, incarnation) = request.session_id.thread().rsplit_once(':').unwrap();
        let (run, path) = prefix.rsplit_once(':').unwrap();
        let origin = ConversationIdentity::Embedded {
            run: run.into(),
            actor: AgentPath(path.into()),
            incarnation: incarnation.into(),
        };
        let operation = |call: &str| OperationId {
            origin: origin.clone(),
            request: request_id.clone(),
            call: CallId(call.into()),
        };
        let item = if path == "/root" {
            let mut step = self.root_step.lock();
            match &*step {
                RootStep::Setup => {
                    let setup = operation("eight-actor-setup");
                    self.clients.issue(&setup);
                    *step = RootStep::AwaitSetup(setup);
                    haskell_call(
                        "eight-actor-setup",
                        &tidepool_testing::fixture_source(
                            "exomonad/host/src/actor_host/embedded_later_failure_scope_setup.hs",
                        ),
                    )
                }
                RootStep::AwaitSetup(setup) => {
                    self.root_displays
                        .send((setup.clone(), display_response(&request, &setup.call.0)))
                        .unwrap();
                    let launch = operation("eight-actor-launch");
                    self.clients.issue(&launch);
                    *step = RootStep::AwaitJoin(launch);
                    haskell_call(
                        "eight-actor-launch",
                        &tidepool_testing::fixture_source(
                            "exomonad/host/src/actor_host/m1_eight_actor_launch.hs",
                        ),
                    )
                }
                RootStep::AwaitJoin(launch) => {
                    self.root_displays
                        .send((launch.clone(), display_response(&request, &launch.call.0)))
                        .unwrap();
                    *step = RootStep::Complete;
                    final_item(
                        "All eight typed replies arrived through their original parent invocation.",
                    )
                }
                RootStep::Complete => panic!("unexpected supervisor model request"),
            }
        } else {
            let display = {
                let mut children = self.children.lock();
                let ordinal = children.len();
                let child = children
                    .entry(origin.clone())
                    .or_insert_with(|| ChildState {
                        ordinal,
                        ..Default::default()
                    });
                assert!(child.ordinal < ACTORS, "only eight measured child actors");
                if let Some(cell) = child.pending.take() {
                    let response = display_response(&request, &cell.operation.call.0);
                    Some((cell, response, Instant::now()))
                } else {
                    None
                }
            };
            if let Some((cell, response, displayed)) = display {
                let (release, released) = tokio::sync::oneshot::channel();
                self.displays
                    .send(Display {
                        cell,
                        response,
                        displayed,
                        release,
                    })
                    .unwrap();
                released
                    .await
                    .expect("measurement owner releases this actor's next sequential cell");
            }
            {
                let mut children = self.children.lock();
                if children.len() == ACTORS {
                    if self.placement.is_some() && !*self.ready.borrow() {
                        // Arrival order is incidental. Assign the fixed workloads
                        // to stable actor paths before any child is unblocked.
                        let mut ordered = children.iter_mut().collect::<Vec<_>>();
                        ordered.sort_by(|(a, _), (b, _)| a.actor().0.cmp(&b.actor().0));
                        for (index, (_, child)) in ordered.into_iter().enumerate() {
                            child.ordinal = index;
                        }
                    }
                    self.ready.send_replace(true);
                }
            }
            let mut ready = self.ready.subscribe();
            while !*ready.borrow_and_update() {
                ready.changed().await.unwrap();
            }
            let reply = if let Some(gate) = &self.placement {
                let expected = {
                    let children = self.children.lock();
                    let child = &children[&origin];
                    Gate::Cell {
                        actor: child.ordinal,
                        sequence: child.next,
                    }
                };
                let mut step = gate.subscribe();
                let observed = *step
                    .wait_for(|step| *step == expected || *step == Gate::Reply)
                    .await
                    .unwrap();
                observed == Gate::Reply
            } else {
                false
            };
            let mut children = self.children.lock();
            let child = children.get_mut(&origin).unwrap();
            let sequence = child.next;
            if !reply && sequence <= PER_ACTOR {
                child.next += 1;
                // Deliberately reuse these provider IDs across actors.
                let call = format!("eight-actor-cell-{sequence}");
                let operation = operation(&call);
                self.clients.issue_display(&operation, sequence > 0);
                child.pending = Some(ActorCell {
                    actor: child.ordinal,
                    sequence,
                    operation,
                    started: Instant::now(),
                });
                haskell_call(&call, &self.workload(child.ordinal, sequence).source)
            } else if child.reply.is_none() {
                let reply = operation("eight-actor-reply");
                self.clients.issue(&reply);
                child.reply = Some(reply);
                haskell_call("eight-actor-reply", "respond (42 :: Int)")
            } else {
                final_item("Measured cells and typed reply complete.")
            }
        };
        ResponsesTurn {
            response_id: format!("eight-actor-{}", uuid::Uuid::new_v4()),
            items: vec![item],
            usage: Usage::default(),
        }
    }
}

#[async_trait]
impl ResponsesTransport for EightActorTransport {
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
    ) -> Result<ResponsesTurn, TransportError> {
        panic!("durable original request identity required")
    }
    async fn create_streaming(
        &self,
        prepared: harness::transport::PreparedProviderRequest,
        sink: mpsc::Sender<harness::transport::sse::StreamEvent>,
    ) -> Result<ResponsesTurn, TransportError> {
        let request_id = prepared.request_id();
        let request = prepared.request().clone();
        let turn = self.turn(request_id, request).await;
        let mut assembly = harness::transport::sse::ResponseAssembly::default();
        for (index, item) in turn.items.iter().enumerate() {
            let event = assembly
                .accept(
                    &serde_json::json!({
                        "type": "response.output_item.done", "output_index": index, "item": item,
                    })
                    .to_string(),
                )?
                .expect("indexed done item emits its completed event");
            let _ = sink.send(event).await;
        }
        Ok(turn)
    }
}

#[tokio::test]
#[ignore = "requires exclusive owned matched measurement daemon"]
async fn production_engine_store_eight_actors_sequential_cells() {
    measure_eight_actors(MeasurementProfile::Full, Schedule::Shared).await
}

#[tokio::test]
#[ignore = "requires the minimal-profile owned measurement daemon"]
async fn production_engine_store_eight_actors_sequential_cells_minimal() {
    measure_eight_actors(MeasurementProfile::Minimal, Schedule::Shared).await
}

#[tokio::test]
#[ignore = "requires exclusive owned matched measurement daemon"]
async fn production_engine_store_eight_actors_distinct_cells() {
    measure_eight_actors(MeasurementProfile::Full, Schedule::Distinct).await
}

#[tokio::test]
#[ignore = "requires the minimal-profile owned measurement daemon"]
async fn production_engine_store_eight_actors_distinct_cells_minimal() {
    measure_eight_actors(MeasurementProfile::Minimal, Schedule::Distinct).await
}

async fn measure_eight_actors(profile: MeasurementProfile, schedule: Schedule) {
    measure_campaign(profile, schedule, None).await
}

#[tokio::test]
#[ignore = "requires an exclusive owned two-worker full-profile daemon"]
async fn production_engine_store_captured_actor_same_worker() {
    measure_campaign(
        MeasurementProfile::Full,
        Schedule::Distinct,
        Some(Placement::Same),
    )
    .await
}

#[tokio::test]
#[ignore = "requires an exclusive owned two-worker full-profile daemon"]
async fn production_engine_store_captured_actor_switched_worker() {
    measure_campaign(
        MeasurementProfile::Full,
        Schedule::Distinct,
        Some(Placement::Switched),
    )
    .await
}

#[tokio::test]
#[ignore = "requires a full-profile daemon with one worker and two concurrent transactions"]
async fn production_engine_store_captured_actor_shared_worker() {
    measure_campaign(
        MeasurementProfile::Full,
        Schedule::Distinct,
        Some(Placement::SharedWorker),
    )
    .await
}

async fn measure_campaign(
    profile: MeasurementProfile,
    schedule: Schedule,
    placement: Option<Placement>,
) {
    profile.check_compiler_profile();
    let trace_path = std::path::PathBuf::from(
        std::env::var_os("TIDEPOOL_PERFORMANCE_COMPILER_TRACE").expect("owned daemon trace"),
    );
    assert!(trace_path.is_absolute());
    let socket = std::path::PathBuf::from(
        std::env::var_os(tidepool_extract_cmd::DAEMON_SOCKET_ENV).unwrap(),
    );
    let endpoint = tidepool_extract_cmd::preflight_compiler_daemon(&socket).unwrap();
    let mut trace = DaemonTrace::open(&trace_path);
    let boots = trace
        .read()
        .into_iter()
        .filter(|row| row["message"] == "compiler daemon ready")
        .collect::<Vec<_>>();
    assert_eq!(boots.len(), 1);
    require_owned_daemon(&boots[0]);
    assert_eq!(boots[0]["producer"], endpoint.producer_hex());
    let epoch = boots[0]["daemon_epoch"].as_str().unwrap();
    if let Some(arm) = placement {
        let (last_worker, last_lane) = arm.target(1);
        assert_eq!(boots[0]["workers"], last_worker + 1);
        assert_eq!(boots[0]["lanes"], last_lane + 1);
    }
    let clients = ClientRequests::for_profile(profile);
    clients
        .subscriber(false)
        .try_init()
        .expect("isolated measurement subscriber");
    let (displays, mut observations) = mpsc::unbounded_channel();
    let (root_displays, mut root_responses) = mpsc::unbounded_channel();
    let (ready, _) = watch::channel(false);
    let transport = Arc::new(EightActorTransport {
        clients: clients.clone(),
        schedule,
        workloads: schedule.workloads(),
        children: Mutex::new(HashMap::new()),
        ready,
        placement: placement.map(|_| watch::channel(Gate::Paused).0),
        root_step: Mutex::new(RootStep::Setup),
        displays,
        root_displays,
    });
    let files = tempfile::tempdir().unwrap();
    let assets = files.path().join("assets");
    std::fs::create_dir_all(&assets).unwrap();
    std::fs::write(assets.join("index.html"), "<!doctype html>").unwrap();
    let secret_file = files.path().join("secret");
    let secret = "offline-eight-actor-measurement-long-secret";
    std::fs::write(&secret_file, secret).unwrap();
    let auth_file = files.path().join("auth.json");
    std::fs::write(&auth_file, "{}").unwrap();
    let settings = EmbeddedLaunchConfig {
        listen: "127.0.0.1:0".parse().unwrap(),
        public_origin_scheme: crate::exomonad::EmbeddedPublicOriginScheme::Https,
        public_origin: None,
        asset_root: assets,
        browser_auth: crate::exomonad::EmbeddedBrowserAuth::Secret,
        session_secret_file: Some(secret_file),
        provider: exomonad_actor::Backend::OpenAIPlan,
        inference_limits: Default::default(),
        credential_file: auth_file,
        compaction_input_tokens: 1_000_000,
        concurrent_jobs: ACTORS + 1,
    };
    let provider: Arc<dyn ResponsesTransport> = transport.clone();
    let mut phases = HostedCampaign::start();
    let fixture = HostedTestRuntime::start(&settings, &provider)
        .await
        .unwrap();
    trace.read();
    let api = format!("http://{}/api", fixture.address);
    let origin = format!("https://{}", fixture.address);
    let client = reqwest::Client::new();
    let login = client
        .post(format!("{api}/session"))
        .header("Origin", &origin)
        .json(&json!({"secret":secret}))
        .send()
        .await
        .unwrap();
    assert_eq!(login.status(), reqwest::StatusCode::OK);
    let cookie = login.headers()[reqwest::header::SET_COOKIE]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap();
    let accepted = client
        .post(format!("{api}/commands"))
        .header("Origin", &origin)
        .header(reqwest::header::COOKIE, cookie)
        .json(&browser_input(
            &browser_target(&fixture.context),
            "Launch eight real captured measurement actors.",
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(accepted.status(), reqwest::StatusCode::ACCEPTED);
    let store = fixture.runtime.store();
    let root = actor_output_origin(
        fixture.runtime.run_identity(),
        fixture.context.actor.identity(),
    );
    let root_projection = |operation: &OperationId| {
        fixture.retained_success_projection(fixture.context.actor.identity(), operation)
    };
    let (setup_operation, setup) =
        tokio::time::timeout(Duration::from_secs(300), root_responses.recv())
            .await
            .expect("supervisor setup settles")
            .expect("supervisor setup receipt");
    assert_eq!(setup, root_projection(&setup_operation));
    assert_eq!(
        retained_committed_display_text(&store, &root, &setup),
        "True"
    );
    phases.setup.push(setup_operation);
    let mut timings = TimingFile::open(profile);
    let mut measured = Vec::new();
    let mut next = [0; ACTORS];
    let mut released_at: Option<Instant> = None;
    let mut completed = HashSet::new();
    let mut pids = [None; 2];
    if transport.placement.is_some() {
        let mut ready = transport.ready.subscribe();
        tokio::time::timeout(Duration::from_secs(300), ready.wait_for(|r| *r))
            .await
            .expect("all captured actors parked at provider")
            .unwrap();
        trace.read();
    }
    // Each arm starts a fresh daemon and the same captured siblings. Give
    // the second transaction slot its own binding history before the primary prefix.
    let waves = match placement {
        None => (0..=PER_ACTOR)
            .map(|sequence| (sequence, None))
            .collect::<Vec<_>>(),
        Some(arm) => vec![
            (0, Some((1, 1))),
            (0, Some((0, 0))),
            (1, Some((0, usize::from(!matches!(arm, Placement::Same))))),
        ],
    };
    for (sequence, placement_step) in waves {
        let lease = if let Some((actor, slot)) = placement_step {
            let lease = IdleTransaction::leave_available(
                placement.unwrap(),
                slot,
                &mut trace,
                epoch,
                &mut pids,
            )
            .await;
            if sequence > 0 && matches!(placement, Some(Placement::SharedWorker)) {
                // Cancel the selected channel while its sibling holds a transaction.
                // The next display must use the rearmed lane and the original World.
                cancel_before_display(&mut trace, pids[slot].unwrap(), slot).await;
            }
            released_at = Some(Instant::now());
            transport
                .placement
                .as_ref()
                .unwrap()
                .send_replace(Gate::Cell { actor, sequence });
            Some(lease)
        } else {
            None
        };
        let mut wave = Vec::new();
        let mut actors = HashSet::new();
        let count = if placement_step.is_some() { 1 } else { ACTORS };
        for _ in 0..count {
            let observed = tokio::time::timeout(Duration::from_secs(300), observations.recv())
                .await
                .unwrap()
                .unwrap();
            assert_eq!(observed.cell.sequence, sequence);
            assert!(actors.insert(observed.cell.actor));
            wave.push(observed);
        }
        // Start at the first release and stop at the last provider observation.
        // Verification and snapshots between waves stay outside both timers.
        let last_display = wave.iter().map(|d| d.displayed).max().unwrap();
        let wave_elapsed_ns = released_at.map(|start| (last_display - start).as_nanos());
        phases.wave(
            sequence > 0,
            wave.iter().map(|d| d.cell.started).min().unwrap(),
            last_display,
            wave.iter().map(|d| &d.cell.operation),
        );
        let mut placement_evidence = if let Some(lease) = lease {
            let observed = &wave[0];
            let (actor, slot) = placement_step.unwrap();
            assert_eq!(observed.cell.actor, actor);
            let rows = lease.close(&mut trace).await;
            if sequence > 0 && matches!(placement, Some(Placement::SharedWorker)) {
                let checks = rows
                    .iter()
                    .filter(|row| {
                        row["message"] == "compiler request finished"
                            && row["request_mode"] == "ensure_exact_inputs"
                    })
                    .count();
                assert_eq!(checks, 1, "lane handoff must reuse the resident world");
            }
            Some(placement_observation(
                &rows,
                &clients.requests(&observed.cell.operation),
                placement.unwrap().target(slot),
                pids[slot].unwrap(),
                &boots[0],
                &mut completed,
            ))
        } else {
            None
        };
        // All children are held at their actual provider display boundary.
        // Snapshot gauges belong to the exact machine owner, never a global delta.
        let nodes = fixture.context.forest.inspect_host_graph().await.unwrap();
        let target = browser_target(&fixture.context);
        let conversations = HashMap::from([(fixture.context.actor.identity(), target.clone())]);
        let mut releases = Vec::new();
        for observed in wave {
            assert_eq!(observed.cell.sequence, next[observed.cell.actor]);
            next[observed.cell.actor] += 1;
            let operation = &observed.cell.operation;
            let claims = store.claims_for_operation(operation).unwrap();
            assert_eq!(claims.len(), 1);
            assert_eq!(claims[0].state, harness::store::ClaimState::Settled);
            let matching = nodes.iter().filter(|node| {
                if node.actor == fixture.context.actor.identity() { return false; }
                let parent = embedded_context::selected_provider_parent(&target.run, node.creator, &nodes, &conversations).unwrap();
                parent.child_path(node.actor) == *operation.origin.actor()
                    && matches!(&operation.origin, ConversationIdentity::Embedded { incarnation, .. } if incarnation == &node.actor.incarnation.0.to_string())
            }).collect::<Vec<_>>();
            assert_eq!(
                matching.len(),
                1,
                "exact measured actor incarnation is in the existing host graph"
            );
            let actor = matching[0].actor;
            assert_eq!(
                observed.response,
                fixture.retained_success_projection(actor, operation),
                "measured display must be the projection of this actor's exact operation"
            );
            let child = actor_output_origin(fixture.runtime.run_identity(), actor);
            let workload = transport.workload(observed.cell.actor, observed.cell.sequence);
            let source = workload.retained_source(&store, operation);
            assert_eq!(
                retained_committed_display_text(&store, &child, &observed.response),
                workload.expected,
                "unexpected displayed workload value for {operation:?}"
            );
            let session = fixture
                .context
                .forest
                .actor_session(actor)
                .await
                .unwrap()
                .expect("exact child session placement");
            let machine = fixture
                .context
                .forest
                .measurement_snapshot_for(actor)
                .await
                .unwrap()
                .expect("paused measured actor has an idle native owner snapshot");
            if observed.cell.sequence > 0 {
                timings.retain(&clients, operation);
            }
            if let Some(evidence) = placement_evidence.take() {
                measured.push(json!({
                    "schema": 1, "arm": placement.unwrap(),
                    "actor_index": observed.cell.actor, "sequence": observed.cell.sequence,
                    "measured": observed.cell.sequence > 0, "operation_id": operation,
                    "elapsed_ns": observed.displayed.duration_since(observed.cell.started).as_nanos(),
                    "workload": workload.workload, "source": source,
                    "source_digest": workload.source_digest, "expected": workload.expected,
                    "compiler_requests": clients.requests(operation), "placement": evidence,
                    "machine_owner": {"actor":actor,"session":session.0}, "machine": machine,
                    "producer": boots[0]["producer"], "daemon_epoch": epoch,
                }));
            } else if observed.cell.sequence > 0 {
                let correlations = clients.requests(operation);
                assert!(!correlations.is_empty());
                measured.push(json!({
                    "schema": 2, "composition": schedule.composition(), "runner_id": "actor_workload",
                    "actor_index": observed.cell.actor, "sequence": observed.cell.sequence - 1,
                    "operation_id": operation,
                    "elapsed_ns": observed.displayed.duration_since(observed.cell.started).as_nanos(),
                    "wave_elapsed_ns": wave_elapsed_ns.expect("measured waves follow warmup"),
                    "completed": true, "displayed": true, "workload": workload.workload,
                    "source": source, "source_digest": workload.source_digest, "daemon_epoch": epoch,
                    "compiler_requests": correlations, "machine_owner": {"actor":actor,"session":session.0},
                    "machine": machine, "counter_scope": "exact-session-gauges-at-display-wave"
                }));
            }
            releases.push(observed.release);
        }
        released_at = Some(Instant::now());
        for release in releases {
            release.send(()).unwrap();
        }
    }
    if let Some(gate) = &transport.placement {
        gate.send_replace(Gate::Reply);
    }
    let replies_started = released_at.expect("all final cells were released");
    let (launch_operation, launch) =
        tokio::time::timeout(Duration::from_secs(300), root_responses.recv())
            .await
            .expect("all eight real typed replies before parent return")
            .expect("supervisor launch receipt");
    let launch_projection = root_projection(&launch_operation);
    assert_ne!(
        setup, launch_projection,
        "the earlier True page cannot satisfy the later operation"
    );
    assert_eq!(launch, launch_projection);
    assert_eq!(
        retained_committed_display_text(&store, &root, &launch),
        "True"
    );
    phases.setup.push(launch_operation);
    {
        let children = transport.children.lock();
        assert_eq!(children.len(), ACTORS);
        for child in children.values() {
            phases
                .replies
                .push(child.reply.clone().expect("child issued its typed reply"));
            assert_eq!(child.next, next[child.ordinal]);
        }
    }
    if placement.is_some() {
        assert_eq!(next, [2, 1, 0, 0, 0, 0, 0, 0]);
        assert_eq!(measured.len(), 3);
    } else {
        assert_eq!(next, [PER_ACTOR + 1; ACTORS]);
    }
    let expected = measured
        .iter()
        .flat_map(|row| row["compiler_requests"].as_array().unwrap())
        .map(CompilerInvocation::from_trace)
        .collect::<BTreeSet<_>>();
    tokio::time::timeout(Duration::from_secs(30), async {
        while completed.len() < expected.len() {
            for row in trace.read() {
                if row["message"] == "compiler request finished"
                    && expected.contains(&CompilerInvocation::from_trace(&row))
                {
                    assert_eq!(row["daemon_epoch"], epoch);
                    assert_eq!(row["daemon_pid"], boots[0]["daemon_pid"]);
                    assert_eq!(row["exit_code"], 0);
                    assert_eq!(row["transport"], "daemon");
                    assert!(row["worker_pid"].as_u64().is_some_and(|pid| pid > 0));
                    assert!(completed.insert(CompilerInvocation::from_trace(&row)));
                }
            }
            if completed.len() == expected.len() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("every exact measured operation joins a real compiler completion");
    assert_eq!(completed.into_iter().collect::<BTreeSet<_>>(), expected);
    let stopping = Instant::now();
    fixture
        .stop(&crate::actor_host::hosted_test_context::ScenarioOutcome::Passed)
        .await
        .expect("supervisor and all child owners acknowledge cleanup");
    phases.report(
        &clients,
        epoch,
        "actor_workload",
        placement,
        replies_started,
        stopping,
    );
    let gc = transaction_gc_diagnostic();
    let prefix = if placement.is_some() {
        "actor-worker-placement"
    } else if gc {
        "actor-performance-diagnostic"
    } else {
        "actor-performance"
    };
    for mut row in measured {
        row["transaction_gc_diagnostic"] = json!(gc);
        row["typed_reply_confirmed"] = json!(true);
        row["owner_cleanup_confirmed"] = json!(true);
        eprintln!("{prefix} {row}");
    }
}

// Hold both transactions through the worker's BEGIN acknowledgements. Release
// only the selected permit until the provider receives the display. In the
// shared arm this proves the second transaction runs inside the first's lifetime.
struct IdleTransaction {
    transaction: CompilerTransaction,
    position: (usize, usize),
    admission: u64,
}

impl IdleTransaction {
    async fn through(trace: &mut DaemonTrace, event: impl Fn(&Value) -> bool) -> Vec<Value> {
        tokio::time::timeout(Duration::from_secs(30), async {
            let mut rows = Vec::new();
            loop {
                let batch = trace.read();
                let seen = batch.iter().any(&event);
                rows.extend(batch);
                if seen {
                    return rows;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("owned daemon observed the transaction barrier")
    }

    async fn acquire(
        arm: Placement,
        trace: &mut DaemonTrace,
        epoch: &str,
        pids: &mut [Option<u64>; 2],
    ) -> Self {
        let transaction = tidepool_runtime::spawn_blocking_in_span(|| {
            ExtractCmd::new()
                .unwrap()
                .bind_owned()
                .unwrap()
                .transaction()
                .unwrap()
        })
        .await
        .unwrap();
        let dequeue = |row: &Value| row["message"] == "compiler job dequeued";
        let rows = Self::through(trace, |row| {
            row["message"] == "compiler transaction started"
        })
        .await;
        let grants = rows.iter().filter(|row| dequeue(row)).collect::<Vec<_>>();
        assert_eq!(grants.len(), 1, "exclusive idle transaction");
        let grant = grants[0];
        assert_eq!(grant["daemon_epoch"], epoch);
        assert_eq!(grant["transaction"], true);
        assert_eq!(grant["compiler_workload"], "foreground");
        assert_eq!(grant["compiler_jobs"], 2);
        assert_eq!(grant["compiler_capabilities"], 2);
        let slot = grant["worker_slot"].as_u64().unwrap() as usize;
        let lane = grant["worker_lane"].as_u64().unwrap() as usize;
        let index = (0..2)
            .find(|&i| arm.target(i) == (slot, lane))
            .expect("declared worker and lane");
        let pid = grant["worker_pid"].as_u64().unwrap();
        let admission = grant["admission_id"].as_u64().unwrap();
        assert!(rows
            .iter()
            .any(|row| row["message"] == "compiler transaction started"
                && row["admission_id"] == admission
                && row["worker_slot"] == slot
                && row["worker_lane"] == lane
                && row["worker_pid"] == pid));
        assert!(pid > 0);
        assert_eq!(
            *pids[index].get_or_insert(pid),
            pid,
            "worker rotated during controlled history"
        );
        Self {
            transaction,
            position: (slot, lane),
            admission,
        }
    }

    async fn close(self, trace: &mut DaemonTrace) -> Vec<Value> {
        let close = tidepool_runtime::spawn_blocking_in_span(move || self.transaction.finish())
            .await
            .unwrap();
        assert_eq!(close, CompilerTransactionClose::Clean);
        Self::through(trace, |row| {
            row["message"] == "compiler resources released"
                && row["admission_id"] == self.admission
                && row["worker_slot"] == self.position.0
                && row["worker_lane"] == self.position.1
        })
        .await
    }

    async fn leave_available(
        arm: Placement,
        slot: usize,
        trace: &mut DaemonTrace,
        epoch: &str,
        pids: &mut [Option<u64>; 2],
    ) -> Self {
        let first = Self::acquire(arm, trace, epoch, pids).await;
        let second = Self::acquire(arm, trace, epoch, pids).await;
        assert_ne!(first.position, second.position);
        assert_eq!(pids[0] == pids[1], matches!(arm, Placement::SharedWorker));
        let (selected, idle) = if first.position == arm.target(slot) {
            (first, second)
        } else {
            (second, first)
        };
        selected.close(trace).await;
        idle
    }
}

async fn cancel_before_display(trace: &mut DaemonTrace, pid: u64, expected_lane: usize) {
    use tidepool_extract_cmd::{
        with_compiler_transaction_cancellable, CompilerCloseReasonDiagnostic,
        CompilerRetirementDiagnostic, CompilerTransactionCancellation, CompilerWorkerDiagnostic,
    };
    let close = tidepool_runtime::spawn_blocking_in_span(|| {
        let cancel = CompilerTransactionCancellation::new();
        let mut observed = None;
        let result = with_compiler_transaction_cancellable(
            cancel.clone(),
            |close| observed = Some(close),
            || {
                let parsed =
                    tidepool_runtime::session::classify_block(&["let probe = True"], &mut |_| {
                        panic!("classification must stay inside the outer transaction")
                    })
                    .unwrap();
                assert_eq!(parsed.len(), 1);
                assert_eq!(parsed[0].binders, ["probe"]);
                cancel.cancel();
            },
        );
        assert_eq!(observed.as_ref(), Some(&result.close));
        result.close.diagnostic()
    })
    .await
    .unwrap();
    assert!(close.resources_retired);
    assert_eq!(close.reason, Some(CompilerCloseReasonDiagnostic::Cancelled));
    let Some(CompilerRetirementDiagnostic::DaemonObserved {
        admission_id,
        worker: CompilerWorkerDiagnostic::LaneRetired { lane },
        termination_error: None,
        ..
    }) = close.retirement
    else {
        panic!("expected a confirmed lane cancellation, observed {close:?}");
    };
    assert_eq!(lane as usize, expected_lane);
    let rows = IdleTransaction::through(trace, |row| {
        row["message"] == "compiler resources released" && row["admission_id"] == admission_id
    })
    .await;
    assert!(rows
        .iter()
        .any(|row| row["message"] == "compiler request finished"
            && row["admission_id"] == admission_id
            && row["worker_pid"] == pid
            && row["worker_lane"] == lane
            && row["exit_code"] == 0));
}

fn placement_observation(
    rows: &[Value],
    requests: &[CompilerInvocation],
    (slot, lane): (usize, usize),
    pid: u64,
    startup: &Value,
    completed: &mut HashSet<CompilerInvocation>,
) -> Value {
    let mut service = Vec::new();
    let mut summaries = Vec::new();
    let mut counts = BTreeMap::<&str, u64>::new();
    let mut world = Vec::new();
    for row in rows {
        if row["message"] == "compiler request finished" {
            let request = CompilerInvocation::from_trace(row);
            assert!(
                requests.contains(&request),
                "interleaved request {request:?}"
            );
            assert!(completed.insert(request));
            assert_eq!(row["daemon_epoch"], startup["daemon_epoch"]);
            assert_eq!(row["daemon_pid"], startup["daemon_pid"]);
            assert_eq!(row["transport"], "daemon");
            assert_eq!(row["exit_code"], 0);
            assert_eq!(row["worker"], slot);
            assert_eq!(row["worker_lane"], lane);
            assert_eq!(row["worker_pid"], pid);
            assert_eq!(row["compiler_workload"], "foreground");
            assert_eq!(row["compiler_jobs"], 2);
            assert_eq!(row["compiler_capabilities"], 2);
            let mode = row["request_mode"].as_str().unwrap();
            if matches!(mode, "world_cell_plan" | "world_cell_prepare") {
                world.push(mode);
            }
            service.push(json!({"mode":mode, "elapsed_ns":row["elapsed_ns"], "worker_rss_mb":row["worker_rss_mb"]}));
        } else if row["message"] == "compiler timing" && row["request_mode"] == "world_cell_prepare"
        {
            let line = row["line"].as_str().unwrap();
            if let Some(raw) = line.strip_prefix("tidepool-compiler-summary ") {
                assert!(requests.contains(&CompilerInvocation::from_trace(row)));
                let summary: Value = serde_json::from_str(raw).unwrap();
                assert_eq!(summary["worker_pid"], pid);
                summaries.push(summary);
            } else if let Some(raw) = line.strip_prefix("tidepool-count name=") {
                let (name, rest) = raw.split_once(" count=").unwrap();
                // Original input sizes and memo headroom are point-in-time
                // gauges. Sum only event counts across preparation stages.
                if name.starts_with("world.cell.")
                    || matches!(
                        name,
                        "original_raw_projected_modules"
                            | "original_raw_cache_hits"
                            | "original_prepared_cache_hits"
                            | "original_prepared_new_modules"
                            | "original_rebound_group_hits"
                            | "original_structure_hits"
                            | "original_structure_misses"
                            | "original_structure_only_offers"
                            | "original_rebound_structure_hits"
                            | "world_selected_evidence_reused"
                            | "exact_scope.certificate_decodes"
                            | "original_support_new_groups"
                    )
                {
                    assert!(requests.contains(&CompilerInvocation::from_trace(row)));
                    *counts.entry(name).or_default() += rest
                        .split_ascii_whitespace()
                        .next()
                        .unwrap()
                        .parse::<u64>()
                        .unwrap();
                }
            }
        }
    }
    assert_eq!(world, ["world_cell_plan", "world_cell_prepare"]);
    assert_eq!(service.len(), requests.len());
    assert!(summaries
        .iter()
        .any(|s| s["owner"] == "WorldPreparation" && s["allocated_bytes"].is_u64()));
    assert!(summaries.iter().any(|s| s["owner"] == "WorldProjection"));
    assert!(
        counts.contains_key("world.cell.canonical_recovery_roots"),
        "missing full-profile canonical counts"
    );
    json!({"worker_slot":slot, "worker_lane":lane, "worker_pid":pid, "jobs":2, "capabilities":2, "service":service,
        "world_prepare_counts":counts, "world_prepare_summaries":summaries})
}
