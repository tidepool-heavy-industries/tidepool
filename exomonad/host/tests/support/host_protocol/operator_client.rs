//! Protected public operator HTTP only; no Store or host implementation access.
use serde_json::{json, Value};
use std::path::Path;

pub struct Operator {
    client: reqwest::Client,
    run: String,
    target: Value,
    output_origin: Value,
    browser: reqwest::Client,
    browser_address: String,
}
impl Operator {
    pub fn notice_owner(&self) -> String {
        format!(
            "{}:{}",
            self.output_origin["nativeActor"].as_str().unwrap(),
            self.output_origin["incarnation"].as_str().unwrap()
        )
    }
    pub async fn from_started(started: &Value) -> Self {
        let run = started["run_id"].as_str().unwrap().to_owned();
        let status = tokio::time::timeout(std::time::Duration::from_secs(30), async {
            loop {
                let status: Value = serde_json::from_slice(
                    &std::fs::read(started["status_path"].as_str().unwrap()).unwrap(),
                )
                .unwrap();
                assert_eq!(status["run_id"], started["run_id"]);
                assert_eq!(status["session"], started["session"]);
                assert_eq!(
                    status["host_generation"],
                    started["status"]["host_generation"]
                );
                if status["actors"].as_array().is_some_and(|actors| {
                    actors
                        .iter()
                        .any(|actor| actor["identity"]["actor"] == "/root")
                }) {
                    break status;
                }
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("the ready host publishes its root projection");
        let actors = status["actors"].as_array().unwrap();
        let roots = actors
            .iter()
            .filter(|actor| actor["identity"]["actor"] == "/root")
            .collect::<Vec<_>>();
        assert_eq!(roots.len(), 1, "one owner-issued root actor: {started}");
        let target = roots[0]["identity"].clone();
        let output_origin = roots[0]["outputOrigin"].clone();
        assert_eq!(target["run"], run);
        let client = reqwest::Client::builder()
            .unix_socket(Path::new(started["operator_socket"].as_str().unwrap()))
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .timeout(std::time::Duration::from_secs(30))
            .build()
            .unwrap();
        Self {
            client,
            run,
            target,
            output_origin,
            browser: reqwest::Client::builder()
                .no_proxy()
                .retry(reqwest::retry::never())
                .timeout(std::time::Duration::from_secs(30))
                .build()
                .unwrap(),
            browser_address: started["status"]["phase"]["browser_address"]
                .as_str()
                .unwrap()
                .into(),
        }
    }
    pub async fn display_text(&self, response: &Value, secret: &str) -> String {
        assert_eq!(response["status"], "committed", "{response}");
        let displays = response["items"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|item| {
                item.get("operations")
                    .map(|operations| {
                        operations
                            .as_array()
                            .unwrap_or_else(|| panic!("invalid operation receipts: {item}"))
                    })
                    .into_iter()
                    .flatten()
            })
            .filter(|operation| {
                operation.get("display").is_some() || operation.get("displayPublication").is_some()
            })
            .collect::<Vec<_>>();
        assert_eq!(
            displays.len(),
            1,
            "one explicit display in this operation: {response}"
        );
        let operation = displays[0];
        assert_eq!(operation["disposition"], "committed", "{response}");
        assert_eq!(
            operation["displayPublication"]["status"], "published",
            "{response}"
        );
        let reference = &operation["display"]["output"];
        assert_eq!(reference, &operation["displayPublication"]["output"]);
        assert_eq!(reference["run"], self.output_origin["run"]);
        let sequence = reference["sequence"].as_i64().unwrap();
        assert!(sequence > 0);
        let mut url =
            reqwest::Url::parse(&format!("http://{}/api/actor-output", self.browser_address))
                .unwrap();
        url.query_pairs_mut()
            .append_pair("run", self.output_origin["run"].as_str().unwrap())
            .append_pair("actor", self.output_origin["nativeActor"].as_str().unwrap())
            .append_pair(
                "incarnation",
                self.output_origin["incarnation"].as_str().unwrap(),
            )
            .append_pair("after", &(sequence - 1).to_string())
            .append_pair("limit", "1");
        // The delivered host uses browser sessions, independently of Harness's
        // optional bearer API. Obtain the opaque cookie through public login.
        let origin = format!("http://{}", self.browser_address);
        let login = self
            .browser
            .post(format!("{origin}/api/session"))
            .header(reqwest::header::ORIGIN, &origin)
            .json(&json!({"secret":secret.trim()}))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap();
        let cookie = login
            .headers()
            .get(reqwest::header::SET_COOKIE)
            .expect("public browser login issues a session cookie")
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .to_owned();
        let page: Value = self
            .browser
            .get(url)
            .header(reqwest::header::ORIGIN, &origin)
            .header(reqwest::header::COOKIE, cookie)
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(page["origin"], self.output_origin);
        let rows = page["outputs"].as_array().unwrap();
        assert_eq!(
            rows.len(),
            1,
            "the exact published output remains available: {page}"
        );
        assert_eq!(rows[0]["reference"]["origin"], self.output_origin);
        assert_eq!(rows[0]["reference"]["sequence"], sequence.to_string());
        assert_eq!(rows[0]["emission"]["origin"], self.output_origin);
        rows[0]["emission"]["page"]["text"]
            .as_str()
            .unwrap()
            .to_owned()
    }
    pub async fn input(&self, text: &str) -> uuid::Uuid {
        let operation = uuid::Uuid::new_v4();
        let response = self
            .client
            .post("http://localhost/host/input")
            .json(&json!({"operation":operation,"target":self.target,"text":text}))
            .send()
            .await
            .expect("uncertain acknowledgement must be inspected, never replayed");
        assert_eq!(
            response.status(),
            reqwest::StatusCode::ACCEPTED,
            "{}",
            response.text().await.unwrap()
        );
        operation
    }
    pub async fn input_status(&self, operation: uuid::Uuid) -> Value {
        let mut url = reqwest::Url::parse("http://localhost/host/input/status").unwrap();
        url.query_pairs_mut()
            .append_pair("run", &self.run)
            .append_pair("operation", &operation.to_string());
        self.client
            .get(url)
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap()
    }
}
