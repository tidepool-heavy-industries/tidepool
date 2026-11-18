use super::*;
use crate::resident_tools::ParkedWaitStop;
use crate::{ActorExitKind, ActorTerminal, RetainedActorExit};
use std::task::Poll;

fn control() -> Arc<crate::WorkbenchExecutionControl> {
    let control = crate::WorkbenchExecutionControl::untracked();
    control.arm_sleep();
    control
}

fn terminal() -> ActorTerminal {
    ActorTerminal {
        kind: ActorExitKind::Cancelled,
        summary: "exact clock owner retirement".into(),
        diagnostic: None,
    }
}

#[tokio::test(start_paused = true)]
async fn timer_expiry_claims_the_original_control_once() {
    let idle_owner = crate::RetainedActorExit::new();
    let control = control();
    let mut wait = Box::pin(wait_sleep_event(
        &control,
        Duration::from_secs(5),
        &idle_owner,
    ));
    assert!(matches!(futures_util::poll!(&mut wait), Poll::Pending));
    tokio::time::advance(Duration::from_secs(5)).await;
    assert!(matches!(wait.await, Ok(())));
    assert!(control.claim_parked_wake(&idle_owner).is_err());
    assert!(control.request_cancellation());
    assert!(control.cancellation_requested());
    // Expiry consumed the timer selection, not the enclosing cell's stop gate.
    control.finish_sleep();
    assert!(control.cancellation_requested());
    assert!(!control.request_cancellation());
}

#[tokio::test(start_paused = true)]
async fn cancellation_before_expiry_wins_when_both_wakes_are_ready() {
    let idle_owner = crate::RetainedActorExit::new();
    let control = control();
    let mut wait = Box::pin(wait_sleep_event(
        &control,
        Duration::from_secs(5),
        &idle_owner,
    ));
    assert!(matches!(futures_util::poll!(&mut wait), Poll::Pending));
    assert!(control.request_cancellation());
    tokio::time::advance(Duration::from_secs(5)).await;
    assert!(matches!(wait.await, Err(ParkedWaitStop::Cancelled)));
    assert!(control.cancellation_requested());
    assert!(control.claim_parked_wake(&idle_owner).is_err());
}

#[tokio::test(start_paused = true)]
async fn expiry_before_late_cancellation_never_becomes_abort_cleanup() {
    let idle_owner = crate::RetainedActorExit::new();
    let control = control();
    let continuation_cancel = control.native_cancel();
    let selected = wait_sleep_event(&control, Duration::ZERO, &idle_owner).await;
    assert!(matches!(selected, Ok(())));
    assert!(!continuation_cancel.load(std::sync::atomic::Ordering::Acquire));
    assert!(control.request_cancellation());
    assert!(continuation_cancel.load(std::sync::atomic::Ordering::Acquire));
    assert!(matches!(selected, Ok(())));
    // The original wake still owns native resume. Finishing that wake cannot
    // erase cancellation delivered to its continuing cell.
    control.finish_sleep();
    assert!(control.cancellation_requested());
    assert!(continuation_cancel.load(std::sync::atomic::Ordering::Acquire));
    control.arm_sleep();
    assert!(matches!(
        wait_sleep_event(&control, Duration::from_secs(300), &idle_owner).await,
        Err(ParkedWaitStop::Cancelled)
    ));
    assert!(!control.request_cancellation());
}

#[tokio::test(start_paused = true)]
async fn cancellation_wake_preserves_unacknowledged_native_cleanup() {
    let idle_owner = crate::RetainedActorExit::new();
    let control = control();
    assert!(control.request_cancellation());
    assert!(matches!(
        wait_sleep_event(&control, Duration::from_secs(300), &idle_owner).await,
        Err(ParkedWaitStop::Cancelled)
    ));
    assert!(control.cancellation_requested());
    // The pure selector cannot claim that the actual native hole was consumed.
    assert!(matches!(
        wait_sleep_event(&control, Duration::from_secs(300), &idle_owner).await,
        Err(ParkedWaitStop::Cancelled)
    ));
    assert!(control.cancellation_requested());
}

#[tokio::test(start_paused = true)]
async fn retirement_selection_keeps_the_exact_terminal_for_its_native_owner() {
    let control = control();
    let retirement = RetainedActorExit::new();
    let mut wait = Box::pin(wait_sleep_event(
        &control,
        Duration::from_secs(300),
        &retirement,
    ));
    assert!(matches!(futures_util::poll!(&mut wait), Poll::Pending));
    let requested = terminal();
    retirement.request_shutdown(requested.clone());
    assert!(matches!(wait.await, Err(ParkedWaitStop::Retired(observed)) if observed == requested));
    assert!(!control.cancellation_requested());
    assert_eq!(control.cancellation_cause(), None);
}

#[tokio::test(start_paused = true)]
async fn dropped_timer_retains_no_independent_control_owner() {
    let idle_owner = crate::RetainedActorExit::new();
    let original = control();
    let weak = Arc::downgrade(&original);
    let mut wait = Box::pin(wait_sleep_event(
        &original,
        Duration::from_secs(300),
        &idle_owner,
    ));
    assert!(matches!(futures_util::poll!(&mut wait), Poll::Pending));
    drop(wait);
    assert!(!original.cancellation_requested());
    assert!(original.request_cancellation());
    drop(original);
    assert!(weak.upgrade().is_none());
}

#[tokio::test(start_paused = true)]
async fn one_cancelled_execution_never_claims_another_timer() {
    let idle_owner = crate::RetainedActorExit::new();
    let first = control();
    let second = control();
    assert!(first.request_cancellation());
    assert!(matches!(
        wait_sleep_event(&first, Duration::from_secs(300), &idle_owner).await,
        Err(ParkedWaitStop::Cancelled)
    ));
    assert!(matches!(
        wait_sleep_event(&second, Duration::ZERO, &idle_owner).await,
        Ok(())
    ));
    assert!(first.cancellation_requested());
    assert!(!second.cancellation_requested());
    assert!(second.request_cancellation());
    second.finish_sleep();
    assert!(second.cancellation_requested());
    assert!(first.cancellation_requested());
    assert!(!first.request_cancellation());
    assert!(first.claim_parked_wake(&idle_owner).is_err());
}

fn retiring_owner() -> crate::RetainedActorExit {
    let owner = crate::RetainedActorExit::new();
    owner.request_shutdown(terminal());
    owner
}

#[tokio::test(start_paused = true)]
async fn prior_retirement_wins_when_timer_expiry_is_also_ready() {
    let control = control();
    let owner = retiring_owner();
    assert!(matches!(
        wait_sleep_event(&control, Duration::ZERO, &owner).await,
        Err(ParkedWaitStop::Retired(observed)) if observed == terminal()
    ));
    assert!(!control.cancellation_requested());
    assert_eq!(control.cancellation_cause(), None);
}
