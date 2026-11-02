//! A loopback Responses peer. Every reply is consumed by the real HTTP transport.
use axum::{body::Body, extract::State, response::Response, routing::post, Router};
use serde_json::{json, Value};
use std::time::Duration;
use tokio::sync::{mpsc, oneshot};

pub const KEY: &str = "public-protocol-synthetic-key";
pub struct Round {
    pub body: Value,
    reply: oneshot::Sender<Vec<u8>>,
}
impl Round {
    pub fn optional_output(&self, call: &str) -> Option<Value> {
        let outputs = self.body["input"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|item| item["type"] == "function_call_output" && item["call_id"] == call)
            .collect::<Vec<_>>();
        assert!(
            outputs.len() <= 1,
            "at most one retained output for {call}: {}",
            self.body
        );
        outputs
            .first()
            .map(|item| serde_json::from_str(item["output"].as_str().unwrap()).unwrap())
    }
    pub fn output(&self, call: &str) -> Value {
        self.optional_output(call)
            .unwrap_or_else(|| panic!("one retained output for {call}: {}", self.body))
    }
    pub fn call(self, call: &str, name: &str, arguments: Value) {
        let tool = self.body["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|tool| tool["name"] == name)
            .expect("the real provider request advertises the tool");
        for field in tool["parameters"]["required"].as_array().unwrap() {
            assert!(
                arguments.get(field.as_str().unwrap()).is_some(),
                "{name}: missing {field}"
            );
        }
        self.raw_call(call, name, serde_json::to_string(&arguments).unwrap());
    }
    pub fn raw_call(self, call: &str, name: &str, arguments: String) {
        self.respond(vec![
            json!({"type":"function_call", "id":format!("item-{call}"),
            "status":"completed", "call_id":call, "name":name, "arguments":arguments}),
        ])
        .expect("the actual provider request remains live");
    }
    fn final_message() -> Vec<Value> {
        vec![
            json!({"type":"message", "id":"finished", "status":"completed",
            "role":"assistant", "content":[{"type":"output_text", "text":"public history complete", "annotations":[]}]}),
        ]
    }
    pub fn finish(self) {
        self.respond(Self::final_message())
            .expect("the actual provider request remains live");
    }
    pub fn finish_while_stopping(self) {
        // Public stop may already have cancelled this exact HTTP receiver.
        let _ = self.respond(Self::final_message());
    }
    fn respond(self, mut items: Vec<Value>) -> Result<(), ()> {
        let id = format!("response-{}", uuid::Uuid::new_v4());
        for item in &mut items {
            item["id"] = json!(format!("{id}-{}", item["id"].as_str().unwrap()));
        }
        let mut events = vec![json!({"type":"response.created", "sequence_number":0,
            "response":{"id":id,"object":"response","status":"in_progress"}})];
        for (index, item) in items.iter().enumerate() {
            events.push(
                json!({"type":"response.output_item.done", "sequence_number":index+1,
                "output_index":index, "item":item}),
            );
        }
        events.push(json!({"type":"response.completed", "sequence_number":items.len()+1,
            "response":{"id":id,"object":"response","status":"completed", "model":self.body["model"],
                "output":items,"usage":{"input_tokens":10,"output_tokens":10,"total_tokens":20}}}));
        let mut bytes = Vec::new();
        for event in events {
            bytes.extend_from_slice(b"data: ");
            serde_json::to_writer(&mut bytes, &event).unwrap();
            bytes.extend_from_slice(b"\n\n");
        }
        self.reply.send(bytes).map_err(|_| ())
    }
}

pub struct Provider {
    pub endpoint: String,
    requests: mpsc::UnboundedReceiver<Round>,
    observed: std::collections::HashSet<Vec<u8>>,
    stop: Option<oneshot::Sender<()>>,
    task: tokio::task::JoinHandle<std::io::Result<()>>,
}
async fn receive(
    State(sender): State<mpsc::UnboundedSender<Round>>,
    request: axum::extract::Request,
) -> Response {
    assert_eq!(
        request.headers()["authorization"].to_str().unwrap(),
        format!("Bearer {KEY}")
    );
    let bytes = axum::body::to_bytes(request.into_body(), 4 * 1024 * 1024)
        .await
        .unwrap();
    let body = serde_json::from_slice(&bytes).unwrap();
    let (reply, response) = oneshot::channel();
    if sender.send(Round { body, reply }).is_err() {
        return Response::builder().status(503).body(Body::empty()).unwrap();
    }
    match response.await {
        Ok(bytes) => Response::builder()
            .header("content-type", "text/event-stream")
            .body(Body::from(bytes))
            .unwrap(),
        Err(_) => Response::builder().status(503).body(Body::empty()).unwrap(),
    }
}
impl Provider {
    pub async fn start() -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}/responses", listener.local_addr().unwrap());
        let (sender, requests) = mpsc::unbounded_channel();
        let (stop, stopped) = oneshot::channel();
        let app = Router::new()
            .route("/responses", post(receive))
            .with_state(sender);
        let task = tokio::spawn(async move {
            axum::serve(listener, app)
                .with_graceful_shutdown(async {
                    let _ = stopped.await;
                })
                .await
        });
        Self {
            endpoint,
            requests,
            observed: Default::default(),
            stop: Some(stop),
            task,
        }
    }
    pub async fn next(&mut self) -> Round {
        let round = tokio::time::timeout(Duration::from_secs(180), self.requests.recv())
            .await
            .expect("production host must make provider progress")
            .expect("loopback listener remains live");
        self.observe(round)
    }
    fn observe(&mut self, round: Round) -> Round {
        assert!(
            self.observed
                .insert(serde_json::to_vec(&round.body).unwrap()),
            "this history forwards each changed provider request once"
        );
        if let Some(root) = std::env::var_os("TIDEPOOL_TEST_ARTIFACT_ROOT") {
            std::fs::write(
                std::path::PathBuf::from(root)
                    .join(format!("provider-request-{}.json", self.observed.len())),
                serde_json::to_vec_pretty(&round.body).unwrap(),
            )
            .unwrap();
        }
        round
    }
    // Public stop has confirmed all host clients retired. A terminal child
    // reply can already have queued its final provider receipt when the parent
    // result wins the race; observe it without reviving the stopped actor.
    pub fn after_stop(&mut self) -> Vec<Round> {
        let mut rounds = Vec::new();
        while let Ok(round) = self.requests.try_recv() {
            rounds.push(self.observe(round));
        }
        rounds
    }
    pub async fn finish(mut self) {
        assert!(
            self.requests.try_recv().is_err(),
            "unexpected extra provider round after public stop"
        );
        let _ = self.stop.take().unwrap().send(());
        tokio::time::timeout(Duration::from_secs(10), &mut self.task)
            .await
            .expect("loopback connections retire after public stop")
            .unwrap()
            .unwrap();
    }
}
impl Drop for Provider {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        self.task.abort();
    }
}
