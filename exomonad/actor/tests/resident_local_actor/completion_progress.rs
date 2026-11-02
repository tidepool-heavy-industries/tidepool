//! The production hosted result acknowledgement is scoped to its own execution.

use super::*;
use exomonad_actor::ContextCheckpointBoundary;

fn boundary(key: &str) -> ContextCheckpointBoundary {
    ContextCheckpointBoundary::external("concurrent-publication".into(), key.into(), key.into())
}

async fn submit_ack(fixture: &ConcurrentResident, key: &str) -> ResidentCellCall {
    let mut acknowledgement = fixture.policy.complete_boxed(boundary(key));
    let initial = std::future::poll_fn(|cx| {
        std::task::Poll::Ready(std::future::Future::poll(acknowledgement.as_mut(), cx))
    })
    .await;
    tokio::spawn(async move {
        match initial {
            std::task::Poll::Ready(reply) => reply,
            std::task::Poll::Pending => acknowledgement.await,
        }
    })
}

#[tokio::test]
#[ignore = "requires the dedicated rooted notebook contract execution group"]
async fn parked_cell_does_not_block_another_calls_acknowledgement_or_control() {
    let markers = ["completion-A", "completion-cancel"];
    let mut fixture = ConcurrentResident::new(194, &markers).await;
    fixture
        .read("completion-seed", "x <- pure (0 :: Int)")
        .await;
    let mut a = fixture.spawn_cell(
        markers[0],
        include_str!("shadow_cell.hs")
            .replace("OLD_BINDING", "oldA")
            .replace("MARKER", markers[0])
            .replace("RESULT_VALUE", "11"),
    );
    let a_execution = fixture.wait_started(markers[0], &mut a).await;
    let own_ack = submit_ack(&fixture, markers[0]).await;
    let b = fixture
        .read(
            "completion-B",
            "b <- pure (42 :: Int)\nif b == 42 then pure () else error \"B binding changed\"",
        )
        .await;
    let before_ack = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        fixture
            .policy
            .reconcile_workbench_boxed(boundary("completion-B")),
    )
    .await
    .expect("settled B reconciliation progresses while A parks")
    .expect("B reconcile reply");
    assert!(
        matches!(
            before_ack,
            exomonad_actor::WorkbenchBoundaryReconciliation::Recovered { .. }
        ),
        "{before_ack:?}"
    );
    let cancellation = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        fixture.policy.cancel_workbench_boxed(
            ConcurrentResident::cell_context("completion-B"),
            exomonad_actor::WorkbenchCancellationCause::Unknown,
        ),
    )
    .await
    .expect("settled B cancellation inspection progresses")
    .expect("B cancellation reply");
    let exomonad_actor::WorkbenchCancellationOutcome::PublicationSettled {
        reply: Ok(retained),
        ..
    } = cancellation
    else {
        panic!("B's committed publication was not retained: {cancellation:?}");
    };
    assert_eq!(serde_json::to_value(retained).unwrap(), b);
    let ack = submit_ack(&fixture, "completion-B").await;
    let acknowledgement = tokio::time::timeout(std::time::Duration::from_secs(5), ack)
        .await
        .expect("B's real result acknowledgement completes before A resumes")
        .expect("B acknowledgement task")
        .expect("B acknowledgement accepted");
    assert!(acknowledgement.is_null());
    fixture
        .check_value("completion-C", "b + (1 :: Int) == 43")
        .await;
    let status = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        fixture.policy.dispatch_json_boxed(ToolInvocation {
            context: Some(ConcurrentResident::cell_context("completion-status")),
            name: "status".into(),
            arguments: ToolArguments::Structured(serde_json::json!({"view": "summary"})),
        }),
    )
    .await
    .expect("status progresses after B acknowledgement")
    .expect("status reply");
    assert_eq!(status["status"], "committed", "{status:?}");
    assert!(
        !a.is_finished() && !own_ack.is_finished(),
        "A's own boundary is still fenced"
    );
    let after_ack = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        fixture
            .policy
            .reconcile_workbench_boxed(boundary("completion-B")),
    )
    .await
    .expect("B acknowledgement remains observable")
    .expect("B settled boundary");
    assert!(matches!(
        after_ack,
        exomonad_actor::WorkbenchBoundaryReconciliation::Settled
    ));
    fixture.release(markers[0]);
    let a_reply = ConcurrentResident::settle(a).await.expect("A resumes");
    assert_eq!(committed_execution(&a_reply), a_execution);
    tokio::time::timeout(std::time::Duration::from_secs(5), own_ack)
        .await
        .expect("A acknowledgement follows actual A settlement")
        .expect("A ack task")
        .expect("A ack accepted");
    let mut cancelled = fixture.spawn_cell(
        markers[1],
        format!(
            "{}\nif True then error \"cancelled suffix must not run\" else pure ()",
            include_str!("shadow_cell.hs")
                .replace("OLD_BINDING", "cancelledOld")
                .replace("MARKER", markers[1])
                .replace("RESULT_VALUE", "99")
        ),
    );
    let cancelled_execution = fixture.wait_started(markers[1], &mut cancelled).await;
    let mut cancellation = fixture.policy.cancel_workbench_boxed(
        ConcurrentResident::cell_context(markers[1]),
        exomonad_actor::WorkbenchCancellationCause::ExplicitCancellation,
    );
    let initial = std::future::poll_fn(|cx| {
        std::task::Poll::Ready(std::future::Future::poll(cancellation.as_mut(), cx))
    })
    .await;
    // wait_started retained this call's exact control. The endpoint's first poll
    // admits cancellation there before awaiting terminal cleanup. Its backend
    // can now settle without holding the cleanup being tested.
    fixture.release(markers[1]);
    let cancellation = match initial {
        std::task::Poll::Ready(result) => result,
        std::task::Poll::Pending => {
            tokio::time::timeout(std::time::Duration::from_secs(30), cancellation)
                .await
                .expect("active cancellation reaches terminal cleanup")
        }
    }
    .expect("active cancellation reply");
    let exomonad_actor::WorkbenchCancellationOutcome::Cancelled {
        execution,
        reply: Err(retained),
    } = cancellation
    else {
        panic!("active cancellation must retain its terminal failure: {cancellation:?}")
    };
    assert_eq!(execution.as_str(), cancelled_execution);
    let exomonad_actor::KernelInvocationFailure::WithCancellation { source, cause } = &retained
    else {
        panic!("active cancellation must retain its typed cause: {retained:?}")
    };
    assert_eq!(
        *cause,
        exomonad_actor::WorkbenchCancellationCause::ExplicitCancellation
    );
    assert!(
        matches!(source.as_ref(),
            exomonad_actor::KernelInvocationFailure::Workbench(failure)
                if failure.execution_failure_kind == Some(tidepool_runtime::session::PreparedFailureKind::Cancelled)
        ),
        "{retained:?}"
    );
    assert!(
        retained
            .to_string()
            .contains("resident invocation cancelled: explicit cancellation"),
        "{retained:?}"
    );
    assert!(!retained
        .to_string()
        .contains("cancelled suffix must not run"));
    let receipts = retained.receipts();
    assert_eq!(
        receipts.len(),
        2,
        "only the prefix and actual current unit ran: {retained:?}"
    );
    assert_eq!(receipts[1].index, 1);
    assert_eq!(
        receipts[1].status,
        tidepool_runtime::session::WorkbenchItemStatus::Stopped
    );
    let returned = ConcurrentResident::settle(cancelled).await.unwrap_err();
    assert!(
        matches!(returned, exomonad_actor::ResidentToolError::Invocation(actual) if actual == retained)
    );

    let next = fixture
        .read(
            "completion-after-cancel",
            "afterCancellation <- pure (41 :: Int)",
        )
        .await;
    assert_eq!(
        next["items"][0]["installedBindings"],
        serde_json::json!(["afterCancellation"])
    );
    fixture
        .check_value(
            "completion-after-cancel-value",
            "afterCancellation + 1 == 42 && b == 42",
        )
        .await;
    let ordinary = ConcurrentResident::settle(fixture.spawn_cell(
        "completion-ordinary-failure",
        "if (41 :: Int) == 42 then pure () else error \"ordinary failure witness\"".into(),
    ))
    .await
    .unwrap_err();
    let exomonad_actor::ResidentToolError::Invocation(ordinary) = ordinary else {
        panic!("ordinary authored failure stays an invocation failure")
    };
    let exomonad_actor::KernelInvocationFailure::Workbench(failure) = &ordinary else {
        panic!("ordinary failure must have settled workbench evidence: {ordinary:?}")
    };
    assert_ne!(
        failure.execution_failure_kind,
        Some(tidepool_runtime::session::PreparedFailureKind::Cancelled)
    );
    assert!(
        ordinary.to_string().contains("ordinary failure witness"),
        "{ordinary:?}"
    );
    fixture
        .check_value(
            "completion-after-ordinary-error",
            "afterCancellation == 41 && b == 42",
        )
        .await;
    fixture.shutdown(&markers).await;
}

#[tokio::test]
#[ignore = "requires the dedicated rooted notebook contract execution group"]
async fn cpu_cutoff_retains_effects_discards_private_names_and_allows_next_cell() {
    let markers = ["cpu-cutoff-prefix"];
    let limit = std::time::Duration::from_secs(1);
    let mut fixture = ConcurrentResident::new_with_cpu_limit(195, &markers, limit).await;
    fixture.read("cpu-seed", "x <- pure (0 :: Int)").await;
    let mut call = fixture.spawn_cell(
        markers[0],
        include_str!("notebook_cpu_cutoff.hs").replace("MARKER", markers[0]),
    );
    let execution = fixture.wait_started(markers[0], &mut call).await;
    assert!(
        tokio::time::timeout(limit + std::time::Duration::from_millis(100), &mut call)
            .await
            .is_err(),
        "the external wait does not spend the native CPU allowance"
    );
    fixture.release(markers[0]);
    let error = ConcurrentResident::settle(call)
        .await
        .expect_err("nonallocating recursion exhausts CPU");
    let exomonad_actor::ResidentToolError::Invocation(failure) = error else {
        panic!("CPU failure retains its invocation evidence: {error:?}");
    };
    let Some(exomonad_actor::WorkbenchCancellationCause::CpuBudgetExceeded(cpu)) =
        failure.cancellation_cause()
    else {
        panic!("the native CPU allowance owns the interruption: {failure:?}");
    };
    assert_eq!(u128::from(cpu.limit_ns), limit.as_nanos());
    assert!(cpu.consumed_ns >= cpu.limit_ns, "{cpu:?}");
    assert!(
        matches!(
            failure.publication(),
            Some(
                tidepool_runtime::session::WorkbenchPublicationOutcome::NotPublished {
                    reason: tidepool_runtime::session::WorkbenchNotPublishedReason::Cancelled
                }
            )
        ),
        "{failure:?}"
    );
    let exomonad_actor::KernelInvocationFailure::WithCancellation { source, .. } = &failure else {
        panic!("CPU cancellation keeps the native failure: {failure:?}");
    };
    assert!(
        matches!(source.as_ref(), exomonad_actor::KernelInvocationFailure::Workbench(native)
        if native.execution_failure_kind == Some(tidepool_runtime::session::PreparedFailureKind::Cancelled)),
        "{failure:?}"
    );
    let receipts = failure.receipts();
    assert_eq!(
        receipts.last().expect("current unit receipt").status,
        tidepool_runtime::session::WorkbenchItemStatus::Stopped
    );
    assert!(
        receipts
            .iter()
            .flat_map(|receipt| &receipt.operations)
            .any(|operation| operation.id.execution.as_str() == execution
                && operation.disposition
                    == tidepool_runtime::session::WorkbenchOperationDisposition::Committed),
        "the completed external operation survives CPU failure: {failure:?}"
    );
    fixture.check_value("cpu-public-unchanged", "x == 0").await;
    for (key, missing) in [
        ("cpu-no-prefix", "cpuPrefix"),
        ("cpu-no-declaration", "cpuUnpublished"),
        ("cpu-no-runaway", "cpuRunaway"),
    ] {
        let rejected = ConcurrentResident::settle(fixture.spawn_cell(key, missing.into()))
            .await
            .expect("missing private name is a checked refusal");
        assert_eq!(rejected["status"], "rejected", "{rejected:?}");
    }
    let next = fixture
        .read("cpu-next", "afterCpu <- pure (41 :: Int)")
        .await;
    assert_eq!(
        next["items"][0]["installedBindings"],
        serde_json::json!(["afterCpu"])
    );
    fixture
        .check_value("cpu-next-value", "afterCpu + 1 == 42 && x == 0")
        .await;
    fixture.shutdown(&markers).await;
}
