//! Public startup refusal: observe the issued root terminal and settled owners.
use super::{provider_http::Provider, workspace_inputs::Workspace};
use serde_json::{json, Value};
use std::{
    fs,
    path::Path,
    time::{Duration, Instant},
};

const MISSING_MODULE: &str = "PublicStartupDependencyMissing";
// A terminal root needs settlement, not the 420s interactive-readiness wait.
// Allow the 90s service shutdown grace plus public lifecycle observation time.
const TERMINAL_SETTLEMENT_BUDGET: Duration = Duration::from_secs(120);

fn read_json(path: &Path) -> Result<Value, String> {
    let bytes = fs::read(path).map_err(|error| error.to_string())?;
    serde_json::from_slice(&bytes).map_err(|error| error.to_string())
}

fn issued_run(workspace: &Workspace, session: &str) -> Option<String> {
    fs::read_to_string(
        workspace
            .path
            .join(".exomonad/sessions")
            .join(session)
            .join("run-id"),
    )
    .ok()
    .map(|run| run.trim().to_owned())
    .filter(|run| !run.is_empty())
}

fn root_terminal(workspace: &Workspace, session: &str) -> Option<Value> {
    let run = issued_run(workspace, session)?;
    let status = read_json(
        &workspace
            .state
            .join("tidepool/exomonad/runs")
            .join(run)
            .join("status.json"),
    )
    .ok()?;
    if status["version"] != 5 || status["root"]["terminal"].is_null() {
        return None;
    }
    Some(status["root"].clone())
}

fn retain(workspace: &Workspace, path: &Path, name: &str) {
    if let Some(artifact) = std::env::var_os("TIDEPOOL_TEST_ARTIFACT_ROOT") {
        if path.exists() {
            fs::copy(path, Path::new(&artifact).join(name)).unwrap();
        }
    }
    eprintln!(
        "public startup evidence retained at {}",
        workspace.root.display()
    );
}

pub async fn missing_module() {
    let provider = Provider::start().await;
    let workspace = Workspace::prepare_missing_module(&provider.endpoint).await;
    let start_report = workspace.root.join("started.json");
    let session = format!("protocol-missing-{}", uuid::Uuid::new_v4());
    let arguments = ["init", "--session", &session, "--no-attach"];
    let started_at = Instant::now();
    let init = workspace.command(&arguments, Some(&start_report));
    tokio::pin!(init);
    let observation = async {
        loop {
            if let Some(root) = root_terminal(&workspace, &session) {
                return (root, Instant::now());
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    tokio::pin!(observation);
    // Never cancel the blocking CLI process on a test deadline: init owns its
    // startup failure settlement and must finish before semantic assertions.
    let (init, observed) = tokio::select! {
        output = &mut init => (output, None),
        root = &mut observation => (init.await, Some(root)),
    };
    let finished_at = Instant::now();
    // Init may settle between polling ticks. The retained status remains the
    // authoritative root observation; only a live sample supplies latency.
    let root = observed
        .as_ref()
        .map(|(root, _)| root.clone())
        .or_else(|| root_terminal(&workspace, &session));
    let report = read_json(&start_report);
    let run = issued_run(&workspace, &session);
    let valid_report = report.as_ref().ok().filter(|report| {
        report["schema"] == 1
            && report["kind"] == "exomonad-lifecycle"
            && report["operation"] == "init"
    });
    let cleanup = valid_report
        .filter(|report| report["result"]["outcome"] == "failed")
        .and_then(|report| report.pointer("/result/cleanup/outcome"))
        .and_then(Value::as_str);
    // A terminated or unexpectedly started root owned more than a compiler.
    // Before host admission, the narrower cleanup outcomes are authoritative.
    let root_owned = root.is_some()
        || valid_report.is_some_and(|report| {
            report["result"]["primary"]["kind"] == "startup_root_terminated"
                || report["result"]["outcome"] == "succeeded"
        });
    let confirmed = cleanup == Some("succeeded")
        || (!root_owned && matches!(cleanup, Some("compiler_retired" | "not_requested")));
    let fallback_path = workspace.root.join("fallback-stopped.json");
    let fallback = if !confirmed {
        if let Some(run) = &run {
            let stopped = workspace
                .command(&["stop", "--run-id", run], Some(&fallback_path))
                .await;
            Some((stopped.status.success(), read_json(&fallback_path)))
        } else {
            None
        }
    } else {
        None
    };
    // Retain the failed report and observation before asserting its meaning.
    let observed_path = workspace.root.join("startup-observation.json");
    fs::write(&observed_path, serde_json::to_vec_pretty(&json!({
        "issued_run":run,
        "init_elapsed_ms":finished_at.duration_since(started_at).as_millis(),
        "root_observed_while_init_running":observed.is_some(),
        "root":root,
        "terminal_settlement_ms":observed.as_ref().map(|(_,at)|finished_at.duration_since(*at).as_millis()),
        "init_exit_code":init.status.code(),
    })).unwrap()).unwrap();
    retain(&workspace, &start_report, "public-missing-started.json");
    retain(
        &workspace,
        &observed_path,
        "public-startup-observation.json",
    );
    retain(
        &workspace,
        &fallback_path,
        "public-startup-fallback-stop.json",
    );
    if !confirmed {
        let (successful, fallback) = fallback.expect(
            "unconfirmed startup ownership has no issued run coordinate; evidence retained",
        );
        let fallback = fallback.expect("canonical fallback stop must retain its report");
        assert!(successful, "canonical fallback stop failed: {fallback}");
        assert_eq!(fallback["result"]["outcome"], "succeeded", "{fallback}");
        let stopped = &fallback["result"]["value"];
        assert_eq!(stopped["run_id"], run.as_deref().unwrap());
        for stage in [
            "host_service_stopped",
            "host_lease_released",
            "compiler_retired",
            "tmux_removed",
        ] {
            assert_eq!(
                stopped["cleanup"][stage], true,
                "fallback stop must confirm {stage}: {fallback}"
            );
        }
    }
    provider.finish().await;
    assert!(
        !init.status.success(),
        "missing authored import must fail public init"
    );
    let report = report.expect("public init retains a typed failure report");
    assert_eq!(report["schema"], 1);
    assert_eq!(report["kind"], "exomonad-lifecycle");
    assert_eq!(report["operation"], "init");
    let failure = &report["result"];
    assert_eq!(failure["outcome"], "failed", "{report}");
    assert_eq!(
        failure["primary"]["kind"], "startup_root_terminated",
        "{report}"
    );
    let root = root.expect("public status retains the authoritative root terminal");
    assert_eq!(
        root["readiness"], "awaiting",
        "root never became interactive: {root}"
    );
    assert_eq!(failure["primary"]["root"], root["actor"], "{report}");
    assert_eq!(
        failure["primary"]["terminal"], root["terminal"],
        "exact actor terminal is retained: {report}"
    );
    assert_eq!(root["terminal"]["kind"], "failed", "{root}");
    assert!(
        root["terminal"]["diagnostic"]["message"]
            .as_str()
            .is_some_and(|message| message.contains(MISSING_MODULE)),
        "actual authored-module diagnostic survives startup settlement: {report}"
    );
    assert_eq!(
        failure["cleanup"]["outcome"], "succeeded",
        "startup already settled its owners: {report}"
    );
    assert!(failure["cleanup"]["compiler_owner"].as_str().is_some());
    assert!(failure["status_publication_error"].is_null(), "{report}");
    if let Some((_, observed_at)) = observed {
        assert!(
            finished_at.duration_since(observed_at) < TERMINAL_SETTLEMENT_BUDGET,
            "terminal root must settle promptly instead of waiting for interactive readiness: {report}"
        );
    }
    fs::remove_dir_all(&workspace.root).unwrap();
}
