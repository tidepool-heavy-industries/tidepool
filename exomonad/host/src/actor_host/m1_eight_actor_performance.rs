//! Eight real captured child actors, sequential cells within each actor.

use super::warm_cell_performance::{
    require_owned_daemon, transaction_gc_diagnostic, ClientRequests, CompilerInvocation,
    DaemonTrace, MeasurementProfile, TimingFile, Workload,
};
use super::*;
use harness::model::{CallId, ConversationIdentity, OperationId, RequestId};
use std::collections::{BTreeSet, HashSet};
use std::time::Instant;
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
                let children = self.children.lock();
                if children.len() == ACTORS {
                    self.ready.send_replace(true);
                }
            }
            let mut ready = self.ready.subscribe();
            while !*ready.borrow_and_update() {
                ready.changed().await.unwrap();
            }
            let mut children = self.children.lock();
            let child = children.get_mut(&origin).unwrap();
            let sequence = child.next;
            child.next += 1;
            if sequence <= PER_ACTOR {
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
            } else if sequence == PER_ACTOR + 1 {
                self.clients.issue(&operation("eight-actor-reply"));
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
    let mut timings = TimingFile::open(profile);
    let mut measured = Vec::new();
    let mut next = [0; ACTORS];
    let mut released_at: Option<Instant> = None;
    for sequence in 0..=PER_ACTOR {
        let mut wave = Vec::new();
        let mut actors = HashSet::new();
        for _ in 0..ACTORS {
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
        let wave_elapsed_ns = released_at.map(|start| {
            wave.iter()
                .map(|d| d.displayed.duration_since(start))
                .max()
                .unwrap()
                .as_nanos()
        });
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
    assert_eq!(transport.children.lock().len(), ACTORS);
    assert_eq!(next, [PER_ACTOR + 1; ACTORS]);
    let expected = measured
        .iter()
        .flat_map(|row| row["compiler_requests"].as_array().unwrap())
        .map(CompilerInvocation::from_trace)
        .collect::<BTreeSet<_>>();
    let mut completed = HashSet::new();
    tokio::time::timeout(Duration::from_secs(30), async {
        loop {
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
    fixture
        .stop(&crate::actor_host::hosted_test_context::ScenarioOutcome::Passed)
        .await
        .expect("supervisor and all child owners acknowledge cleanup");
    let gc = transaction_gc_diagnostic();
    let prefix = if gc {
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
