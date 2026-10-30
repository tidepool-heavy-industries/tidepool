use super::*;

fn open_paths<T, R>(rows: &Path, cursor: &Path) -> Result<DurableInbox<T, R>, InboxError>
where
    T: Clone + Serialize + DeserializeOwned,
    R: Clone + PartialEq + Serialize + DeserializeOwned,
{
    let parent = rows.parent().expect("test row has a parent");
    assert_eq!(Some(parent), cursor.parent());
    let anchor = DirectoryAnchor::open_existing(parent).unwrap();
    DurableInbox::open(
        &anchor,
        rows.file_name().expect("test row has a name"),
        cursor.file_name().expect("test cursor has a name"),
    )
}

fn inbox() -> (tempfile::TempDir, PathBuf, PathBuf, DurableInbox<String>) {
    let dir = tempfile::tempdir().unwrap();
    let rows = dir.path().join("inbox/rows.jsonl");
    let cursor = dir.path().join("inbox/cursor");
    let anchor = DirectoryAnchor::open_existing(dir.path()).unwrap();
    anchor.create_dir_all("inbox").unwrap();
    let inbox = DurableInbox::open(&anchor, "inbox/rows.jsonl", "inbox/cursor").unwrap();
    (dir, rows, cursor, inbox)
}

#[test]
fn invalid_cursor_path_is_rejected_before_rows_parent_creation() {
    let dir = tempfile::tempdir().unwrap();
    let anchor = DirectoryAnchor::open_existing(dir.path()).unwrap();
    assert!(DurableInbox::<String>::open(&anchor, "new/rows.jsonl", "../outside/cursor",).is_err());
    assert!(!dir.path().join("new").exists());
    let inbox = DurableInbox::<String>::open(&anchor, "new/rows.jsonl", "new/cursor").unwrap();
    assert_eq!(
        inbox
            .publish("accepted after retry".into())
            .unwrap()
            .sequence,
        1
    );
}

#[test]
fn unacknowledged_rows_survive_reopen_and_sequences_continue() {
    let (_dir, rows, cursor, inbox) = inbox();
    assert_eq!(inbox.publish("one".into()).unwrap().sequence, 1);
    assert_eq!(inbox.publish("two".into()).unwrap().sequence, 2);
    inbox.acknowledge(1).unwrap();
    drop(inbox);

    let reopened = open_paths::<String, ()>(&rows, &cursor).unwrap();
    assert_eq!(reopened.cursor(), 1);
    assert_eq!(
        reopened.pending().unwrap(),
        vec![DurableEnvelope {
            sequence: 2,
            payload: "two".to_string(),
            publication: None,
            receipt_context: None,
            redelivery: None,
        }]
    );
    assert_eq!(reopened.publish("three".into()).unwrap().sequence, 3);
}

#[test]
fn acknowledgement_is_monotonic_and_bounded_by_published_data() {
    let (_dir, _rows, _cursor, inbox) = inbox();
    inbox.publish("one".into()).unwrap();
    inbox.acknowledge(1).unwrap();
    inbox.acknowledge(1).unwrap();
    assert!(matches!(
        inbox.acknowledge(0),
        Err(InboxError::AckRegression { .. })
    ));
    assert!(matches!(
        inbox.acknowledge(2),
        Err(InboxError::AckBeyondEnd { .. })
    ));
}

#[test]
fn a_cursor_beyond_the_log_is_corruption_not_silent_message_loss() {
    let (_dir, rows, cursor, inbox) = inbox();
    inbox.publish("one".into()).unwrap();
    drop(inbox);
    std::fs::write(
        &cursor,
        br#"{"version":2,"checkpoint":{"sequence":2,"watermarks":{},"receipts":{}}}"#,
    )
    .unwrap();
    assert!(matches!(
        open_paths::<String, ()>(&rows, &cursor),
        Err(InboxError::Corrupt(_))
    ));
}

#[test]
fn acknowledged_prefixes_compact_without_resetting_sequence_identity() {
    let (_dir, rows, cursor, inbox) = inbox();
    for sequence in 1..=COMPACT_ACKNOWLEDGED_ROWS {
        let envelope = inbox.publish(format!("message-{sequence}")).unwrap();
        inbox.acknowledge(envelope.sequence).unwrap();
    }
    assert_eq!(std::fs::read_to_string(&rows).unwrap(), "");
    drop(inbox);

    let reopened = open_paths::<String, ()>(&rows, &cursor).unwrap();
    assert_eq!(reopened.cursor(), COMPACT_ACKNOWLEDGED_ROWS);
    assert_eq!(
        reopened.publish("next".into()).unwrap().sequence,
        COMPACT_ACKNOWLEDGED_ROWS + 1
    );
}

#[test]
fn unsupported_checkpoints_are_rejected_before_tail_repair_without_mutation() {
    let (_dir, rows, cursor, inbox) = inbox();
    inbox.publish("first".into()).unwrap();
    inbox.acknowledge(1).unwrap();
    let current = std::fs::read(&cursor).unwrap();
    drop(inbox);
    use std::io::Write as _;
    std::fs::OpenOptions::new()
        .append(true)
        .open(&rows)
        .unwrap()
        .write_all(b"{\"sequence\":")
        .unwrap();
    let retained_rows = std::fs::read(&rows).unwrap();
    for unsupported in [
        b"1".as_slice(),
        br#"{"sequence":1,"watermarks":{}}"#,
        br#"{"version":1,"checkpoint":{"sequence":1,"watermarks":{},"receipts":{}}}"#,
        br#"{"version":3,"checkpoint":{"sequence":1,"watermarks":{},"receipts":{}}}"#,
    ] {
        std::fs::write(&cursor, unsupported).unwrap();
        assert!(matches!(
            open_paths::<String, ()>(&rows, &cursor),
            Err(InboxError::Corrupt(_))
        ));
        assert!(matches!(
            read_checkpoint::<()>(&cursor),
            Err(InboxError::Corrupt(_))
        ));
        assert_eq!(std::fs::read(&cursor).unwrap(), unsupported);
        assert_eq!(std::fs::read(&rows).unwrap(), retained_rows);
    }
    std::fs::write(&cursor, current).unwrap();
    let reopened = open_paths::<String, ()>(&rows, &cursor).unwrap();
    assert_eq!(reopened.cursor(), 1);
    assert_eq!(reopened.publish("next".into()).unwrap().sequence, 2);
}

#[test]
fn publication_watermark_survives_reopen_ack_and_compaction() {
    let (_dir, rows, cursor, inbox) = inbox();
    let first = inbox
        .publish_latest("actor-thread".into(), 10, "failed".into())
        .unwrap()
        .unwrap();
    drop(inbox);
    let reopened = open_paths::<String, ()>(&rows, &cursor).unwrap();
    assert!(reopened
        .publish_latest("actor-thread".into(), 10, "replay".into())
        .unwrap()
        .is_none());
    assert_eq!(reopened.pending().unwrap().len(), 1);
    reopened.acknowledge(first.sequence).unwrap();
    for _ in 1..COMPACT_ACKNOWLEDGED_ROWS {
        let row = reopened.publish("ordinary".into()).unwrap();
        reopened.acknowledge(row.sequence).unwrap();
    }
    assert_eq!(std::fs::read_to_string(&rows).unwrap(), "");
    drop(reopened);
    let reopened = open_paths::<String, ()>(&rows, &cursor).unwrap();
    assert!(reopened
        .publish_latest("actor-thread".into(), 9, "delayed".into())
        .unwrap()
        .is_none());
    assert!(reopened
        .publish_latest("actor-thread".into(), 10, "replay".into())
        .unwrap()
        .is_none());
    assert!(reopened
        .publish_latest("actor-thread".into(), 11, "new failure".into())
        .unwrap()
        .is_some());
    assert!(reopened
        .publish_latest("another-incarnation".into(), 10, "independent".into())
        .unwrap()
        .is_some());
}

fn tracked() -> (
    tempfile::TempDir,
    PathBuf,
    PathBuf,
    DurableInbox<String, String>,
) {
    let dir = tempfile::tempdir().unwrap();
    let rows = dir.path().join("rows.jsonl");
    let cursor = dir.path().join("cursor");
    let anchor = DirectoryAnchor::open_existing(dir.path()).unwrap();
    let inbox = DurableInbox::open(&anchor, "rows.jsonl", "cursor").unwrap();
    (dir, rows, cursor, inbox)
}

fn phase(inbox: &DurableInbox<String, String>, sequence: u64) -> DeliveryPhase {
    match inbox.observe_receipt(sequence).unwrap() {
        ReceiptLookup::Retained(evidence) => evidence.phase,
        ReceiptLookup::Unavailable => panic!("receipt unavailable"),
    }
}

#[test]
fn current_checkpoint_precedes_tracked_publication_and_missing_evidence_refuses_reopen() {
    let (_dir, rows, cursor, inbox) = tracked();
    let untracked = inbox.publish("untracked".into()).unwrap();
    inbox.acknowledge(untracked.sequence).unwrap();
    let checkpoint: VersionedCheckpoint<String> =
        serde_json::from_slice(&std::fs::read(&cursor).unwrap()).unwrap();
    assert_eq!(checkpoint.version, 2);
    let row = inbox
        .publish_tracked("tracked".into(), "sender".into())
        .unwrap();
    drop(inbox);
    let reopened = open_paths::<String, String>(&rows, &cursor).unwrap();
    assert_eq!(phase(&reopened, row.sequence), DeliveryPhase::Accepted);
    drop(reopened);
    std::fs::remove_file(&cursor).unwrap();
    let retained = std::fs::read(&rows).unwrap();
    assert!(
        matches!(open_paths::<String, String>(&rows, &cursor), Err(InboxError::Corrupt(detail))
        if detail.contains("prepublication checkpoint"))
    );
    assert!(!cursor.exists());
    assert_eq!(std::fs::read(&rows).unwrap(), retained);
}

#[test]
fn pre_send_fence_survives_drop_and_reopen_and_cannot_be_retried_or_acked() {
    let (_dir, rows, cursor, inbox) = tracked();
    let row = inbox
        .publish_tracked("message".into(), "sender".into())
        .unwrap();
    let attempt = inbox.begin_tracked_delivery(row.sequence).unwrap();
    assert_eq!(attempt.envelope().payload, "message");
    assert_eq!(phase(&inbox, row.sequence), DeliveryPhase::InFlight);
    drop(attempt);
    assert_eq!(phase(&inbox, row.sequence), DeliveryPhase::Unconfirmed);
    assert!(matches!(
        inbox.begin_tracked_delivery(row.sequence),
        Err(InboxError::ReceiptTransition { .. })
    ));
    assert!(matches!(
        inbox.acknowledge(row.sequence),
        Err(InboxError::TrackedBarrier { .. })
    ));
    drop(inbox);
    let reopened = open_paths::<String, String>(&rows, &cursor).unwrap();
    assert_eq!(phase(&reopened, row.sequence), DeliveryPhase::Unconfirmed);
    assert!(reopened.begin_tracked_delivery(row.sequence).is_err());
    // Late, exact correlation can establish presentation without resubmitting.
    reopened
        .confirm_presented_exact(row.sequence, &"sender".into())
        .unwrap();
    assert_eq!(phase(&reopened, row.sequence), DeliveryPhase::Presented);
    assert_eq!(reopened.cursor(), row.sequence);
}

#[test]
fn submitted_is_not_presented_and_provenance_survives_compaction_and_reopen() {
    let (_dir, rows, cursor, inbox) = tracked();
    let row = inbox
        .publish_tracked("message".into(), "actor-7@3".into())
        .unwrap();
    assert!(matches!(
        inbox.confirm_presented_exact(row.sequence, &"actor-7@3".into()),
        Err(InboxError::ReceiptTransition {
            phase: DeliveryPhase::Accepted,
            ..
        })
    ));
    inbox
        .begin_tracked_delivery(row.sequence)
        .unwrap()
        .submitted()
        .unwrap();
    assert_eq!(phase(&inbox, row.sequence), DeliveryPhase::Submitted);
    assert_eq!(inbox.cursor(), 0);
    assert!(matches!(
        inbox.acknowledge(row.sequence),
        Err(InboxError::TrackedBarrier { .. })
    ));
    drop(inbox);
    let reopened = open_paths::<String, String>(&rows, &cursor).unwrap();
    assert_eq!(phase(&reopened, row.sequence), DeliveryPhase::Submitted);
    assert_eq!(reopened.cursor(), 0);
    reopened
        .confirm_presented_exact(row.sequence, &"actor-7@3".into())
        .unwrap();
    for _ in 1..COMPACT_ACKNOWLEDGED_ROWS {
        let row = reopened.publish("legacy".into()).unwrap();
        reopened.acknowledge(row.sequence).unwrap();
    }
    assert_eq!(std::fs::read_to_string(&rows).unwrap(), "");
    drop(reopened);
    let reopened = open_paths::<String, String>(&rows, &cursor).unwrap();
    assert_eq!(
        reopened.observe_receipt(row.sequence).unwrap(),
        ReceiptLookup::Retained(ReceiptEvidence {
            context: "actor-7@3".into(),
            phase: DeliveryPhase::Presented
        })
    );
}

#[test]
fn proven_not_submitted_releases_only_its_attempt_and_mixed_queue_stops_at_tracked_row() {
    let (_dir, _rows, _cursor, inbox) = tracked();
    let before = inbox.publish("before".into()).unwrap();
    let tracked = inbox
        .publish_tracked("tracked".into(), "owner".into())
        .unwrap();
    let after = inbox.publish("after".into()).unwrap();
    assert_eq!(inbox.legacy_pending_prefix().unwrap(), vec![before.clone()]);
    assert!(inbox.begin_tracked_delivery(tracked.sequence).is_err());
    assert!(inbox.acknowledge(after.sequence).is_err());
    inbox.acknowledge(before.sequence).unwrap();
    assert!(inbox.legacy_pending_prefix().unwrap().is_empty());
    inbox
        .begin_tracked_delivery(tracked.sequence)
        .unwrap()
        .not_submitted()
        .unwrap();
    assert_eq!(phase(&inbox, tracked.sequence), DeliveryPhase::Accepted);
    inbox
        .begin_tracked_delivery(tracked.sequence)
        .unwrap()
        .submitted()
        .unwrap();
    assert!(inbox.legacy_pending_prefix().unwrap().is_empty());
    assert!(matches!(
        inbox.acknowledge(after.sequence),
        Err(InboxError::TrackedBarrier { sequence }) if sequence == tracked.sequence
    ));
    inbox
        .confirm_presented_exact(tracked.sequence, &"owner".into())
        .unwrap();
    assert_eq!(inbox.legacy_pending_prefix().unwrap(), vec![after.clone()]);
    inbox.acknowledge(after.sequence).unwrap();
}

#[test]
fn quota_evicts_only_acknowledged_evidence_and_old_receipts_become_unavailable() {
    let (_dir, rows, cursor, inbox) = tracked();
    for _ in 0..MAX_RETAINED_RECEIPTS {
        let row = inbox
            .publish_tracked("message".into(), "owner".into())
            .unwrap();
        inbox
            .begin_tracked_delivery(row.sequence)
            .unwrap()
            .submitted()
            .unwrap();
        inbox
            .confirm_presented_exact(row.sequence, &"owner".into())
            .unwrap();
    }
    let row = inbox
        .publish_tracked("latest".into(), "owner".into())
        .unwrap();
    assert_eq!(
        inbox.observe_receipt(1).unwrap(),
        ReceiptLookup::Unavailable
    );
    assert_eq!(
        inbox.observe_receipt(row.sequence + 1).unwrap(),
        ReceiptLookup::Unavailable
    );
    drop(inbox);
    let reopened = open_paths::<String, String>(&rows, &cursor).unwrap();
    assert_eq!(
        reopened.observe_receipt(1).unwrap(),
        ReceiptLookup::Unavailable
    );
    assert_eq!(phase(&reopened, row.sequence), DeliveryPhase::Accepted);
}

#[test]
fn unresolved_receipts_and_context_size_are_bounded_without_losing_fences() {
    let (_dir, _rows, _cursor, inbox) = tracked();
    assert!(matches!(
        inbox.publish_tracked("large".into(), "x".repeat(MAX_RECEIPT_CONTEXT_BYTES)),
        Err(InboxError::ReceiptContextTooLarge { .. })
    ));
    let first = inbox
        .publish_tracked("first".into(), "x".repeat(4000))
        .unwrap();
    inbox
        .begin_tracked_delivery(first.sequence)
        .unwrap()
        .unconfirmed()
        .unwrap();
    let mut count = 1;
    while inbox
        .publish_tracked("next".into(), "x".repeat(4000))
        .is_ok()
    {
        count += 1;
    }
    assert!(count < MAX_RETAINED_RECEIPTS);
    assert_eq!(phase(&inbox, first.sequence), DeliveryPhase::Unconfirmed);
    assert!(matches!(
        inbox.publish_tracked("next".into(), "x".repeat(4000)),
        Err(InboxError::ReceiptCapacity)
    ));
}

#[test]
fn uncertain_append_never_reuses_a_sequence_until_reopen_reconciles_the_row() {
    let (_dir, rows, cursor, inbox) = tracked();
    *lock(&inbox.fault) = Some(FaultPoint::AfterAppend);
    assert!(matches!(
        inbox.publish_tracked("written".into(), "owner".into()),
        Err(InboxError::UncertainWrite {
            operation: InboxWriteOperation::Append,
            ..
        })
    ));
    assert!(matches!(
        inbox.publish("retry".into()),
        Err(InboxError::Poisoned)
    ));
    assert!(matches!(inbox.pending(), Err(InboxError::Poisoned)));
    drop(inbox);
    let reopened = open_paths::<String, String>(&rows, &cursor).unwrap();
    assert_eq!(lock_state(&reopened.state).pending.len(), 1);
    assert_eq!(phase(&reopened, 1), DeliveryPhase::Accepted);
    assert_eq!(reopened.publish("new".into()).unwrap().sequence, 2);
}

#[test]
fn uncertain_fence_write_cannot_escape_as_a_send_permit() {
    let (_dir, rows, cursor, inbox) = tracked();
    let row = inbox
        .publish_tracked("message".into(), "owner".into())
        .unwrap();
    *lock(&inbox.fault) = Some(FaultPoint::AfterCheckpoint);
    assert!(matches!(
        inbox.begin_tracked_delivery(row.sequence),
        Err(InboxError::UncertainWrite {
            operation: InboxWriteOperation::Checkpoint,
            ..
        })
    ));
    assert!(matches!(
        inbox.begin_tracked_delivery(row.sequence),
        Err(InboxError::Poisoned)
    ));
    drop(inbox);
    let reopened = open_paths::<String, String>(&rows, &cursor).unwrap();
    assert_eq!(phase(&reopened, row.sequence), DeliveryPhase::Unconfirmed);
    assert!(reopened.begin_tracked_delivery(row.sequence).is_err());
}

#[test]
fn future_and_malformed_checkpoints_and_provenance_disagreement_fail_closed() {
    let (_dir, rows, cursor, inbox) = tracked();
    let row = inbox
        .publish_tracked("message".into(), "owner".into())
        .unwrap();
    inbox
        .begin_tracked_delivery(row.sequence)
        .unwrap()
        .submitted()
        .unwrap();
    drop(inbox);
    let original = std::fs::read(&cursor).unwrap();
    for version in [
        serde_json::json!(3),
        serde_json::json!("1"),
        serde_json::json!(-1),
    ] {
        let mut value: serde_json::Value = serde_json::from_slice(&original).unwrap();
        value["version"] = version;
        std::fs::write(&cursor, serde_json::to_vec(&value).unwrap()).unwrap();
        assert!(open_paths::<String, String>(&rows, &cursor).is_err());
    }
    let mut value: serde_json::Value = serde_json::from_slice(&original).unwrap();
    value["checkpoint"]["receipts"]["1"]["context"] = serde_json::json!("forged");
    std::fs::write(&cursor, serde_json::to_vec(&value).unwrap()).unwrap();
    assert!(open_paths::<String, String>(&rows, &cursor).is_err());
    value["checkpoint"]["receipts"]["1"]["context"] = serde_json::json!("owner");
    value["checkpoint"]["receipts"]["2"] =
        serde_json::json!({"context":"owner", "phase":"accepted"});
    std::fs::write(&cursor, serde_json::to_vec(&value).unwrap()).unwrap();
    assert!(open_paths::<String, String>(&rows, &cursor).is_err());
}

#[test]
fn presentation_racing_with_submission_is_monotone_and_exact() {
    let (_dir, _rows, _cursor, inbox) = tracked();
    let row = inbox
        .publish_tracked("message".into(), "owner".into())
        .unwrap();
    let attempt = inbox.begin_tracked_delivery(row.sequence).unwrap();
    assert!(matches!(
        inbox.confirm_presented_exact(row.sequence + 1, &"owner".into()),
        Err(InboxError::ReceiptUnavailable { .. })
    ));
    inbox
        .confirm_presented_exact(row.sequence, &"owner".into())
        .unwrap();
    attempt.submitted().unwrap();
    assert_eq!(phase(&inbox, row.sequence), DeliveryPhase::Presented);
}

#[test]
fn late_terminal_negative_advances_without_claiming_presentation() {
    let (_dir, rows, cursor, inbox) = tracked();
    let withdrawn = inbox
        .publish_tracked("cancelled".into(), "run-a/inbox/actor-7.1".into())
        .unwrap();
    inbox
        .confirm_withdrawn(withdrawn.sequence, &"run-a/inbox/actor-7.1".into())
        .unwrap();
    assert_eq!(phase(&inbox, withdrawn.sequence), DeliveryPhase::Withdrawn);
    assert_eq!(inbox.cursor(), withdrawn.sequence);

    let rejected = inbox
        .publish_tracked("invalid".into(), "run-a/inbox/actor-7.1".into())
        .unwrap();
    inbox
        .begin_tracked_delivery(rejected.sequence)
        .unwrap()
        .unconfirmed()
        .unwrap();
    inbox
        .confirm_rejected(rejected.sequence, &"run-a/inbox/actor-7.1".into())
        .unwrap();
    assert_eq!(phase(&inbox, rejected.sequence), DeliveryPhase::Rejected);
    assert_eq!(inbox.cursor(), rejected.sequence);
    drop(inbox);

    let reopened = open_paths::<String, String>(&rows, &cursor).unwrap();
    assert_eq!(
        phase(&reopened, withdrawn.sequence),
        DeliveryPhase::Withdrawn
    );
    assert_eq!(phase(&reopened, rejected.sequence), DeliveryPhase::Rejected);
}

#[test]
fn compacted_is_durable_terminal_no_redispatch_and_blocks_later_rows() {
    let (_dir, rows, cursor, inbox) = tracked();
    let context = "run-a/inbox/actor-7.1".to_string();
    let compacted = inbox
        .publish_tracked("lost evidence".into(), context.clone())
        .unwrap();
    let later = inbox
        .publish_tracked("must not overtake".into(), context.clone())
        .unwrap();
    drop(inbox.begin_tracked_delivery(compacted.sequence).unwrap());
    drop(inbox);

    // A lost acknowledgement leaves InFlight on disk. Reopen converts it to
    // query-only Unconfirmed, and late native evidence settles that exact row.
    let inbox = open_paths::<String, String>(&rows, &cursor).unwrap();
    assert_eq!(
        phase(&inbox, compacted.sequence),
        DeliveryPhase::Unconfirmed
    );
    assert!(inbox.begin_tracked_delivery(compacted.sequence).is_err());
    inbox
        .confirm_compacted_exact(compacted.sequence, &context)
        .unwrap();

    assert_eq!(phase(&inbox, compacted.sequence), DeliveryPhase::Compacted);
    assert_eq!(phase(&inbox, later.sequence), DeliveryPhase::Accepted);
    assert_eq!(inbox.cursor(), 0);
    assert!(inbox.begin_tracked_delivery(compacted.sequence).is_err());
    assert!(inbox.begin_tracked_delivery(later.sequence).is_err());
    drop(inbox);

    let reopened = open_paths::<String, String>(&rows, &cursor).unwrap();
    assert_eq!(
        phase(&reopened, compacted.sequence),
        DeliveryPhase::Compacted
    );
    assert_eq!(phase(&reopened, later.sequence), DeliveryPhase::Accepted);
    assert_eq!(reopened.cursor(), 0);
    assert!(reopened.begin_tracked_delivery(compacted.sequence).is_err());
    assert!(reopened.begin_tracked_delivery(later.sequence).is_err());
}

#[test]
fn uncertain_compacted_checkpoint_reopens_exact_terminal_fence() {
    let (_dir, rows, cursor, inbox) = tracked();
    let context = "run-a/inbox/actor-7.1".to_string();
    let row = inbox
        .publish_tracked("lost evidence".into(), context.clone())
        .unwrap();
    let later = inbox
        .publish_tracked("must remain behind".into(), context.clone())
        .unwrap();
    inbox
        .begin_tracked_delivery(row.sequence)
        .unwrap()
        .unconfirmed()
        .unwrap();

    assert!(matches!(
        inbox.confirm_compacted_exact(row.sequence, &"another actor".into()),
        Err(InboxError::ReceiptContextMismatch { sequence }) if sequence == row.sequence
    ));
    assert_eq!(phase(&inbox, row.sequence), DeliveryPhase::Unconfirmed);

    *lock(&inbox.fault) = Some(FaultPoint::AfterCheckpoint);
    assert!(matches!(
        inbox.confirm_compacted_exact(row.sequence, &context),
        Err(InboxError::UncertainWrite {
            operation: InboxWriteOperation::Checkpoint,
            ..
        })
    ));
    assert!(matches!(
        inbox.observe_receipt(row.sequence),
        Err(InboxError::Poisoned)
    ));
    drop(inbox);

    let reopened = open_paths::<String, String>(&rows, &cursor).unwrap();
    assert_eq!(phase(&reopened, row.sequence), DeliveryPhase::Compacted);
    assert_eq!(phase(&reopened, later.sequence), DeliveryPhase::Accepted);
    assert_eq!(reopened.cursor(), 0);
    assert!(reopened.begin_tracked_delivery(row.sequence).is_err());
    assert!(reopened.begin_tracked_delivery(later.sequence).is_err());
    assert!(matches!(
        reopened.confirm_presented_exact(row.sequence, &context),
        Err(InboxError::ReceiptTransition { .. })
    ));
}

#[test]
fn late_evidence_requires_the_original_immutable_scope() {
    let (_dir, _rows, _cursor, inbox) = tracked();
    let row = inbox
        .publish_tracked("message".into(), "run-a/inbox/actor-1.1".into())
        .unwrap();
    drop(inbox.begin_tracked_delivery(row.sequence).unwrap());

    assert!(matches!(
        inbox.confirm_admitted(row.sequence, &"run-b/inbox/actor-1.1".into()),
        Err(InboxError::ReceiptContextMismatch { sequence }) if sequence == row.sequence
    ));
    assert_eq!(phase(&inbox, row.sequence), DeliveryPhase::Unconfirmed);
    inbox
        .confirm_admitted(row.sequence, &"run-a/inbox/actor-1.1".into())
        .unwrap();
    assert_eq!(phase(&inbox, row.sequence), DeliveryPhase::Submitted);
}

#[test]
fn conflicting_terminal_evidence_does_not_overwrite_the_first_result() {
    let (_dir, _rows, _cursor, inbox) = tracked();
    let context = "run/inbox/actor".to_string();
    let row = inbox
        .publish_tracked("message".into(), context.clone())
        .unwrap();
    inbox.confirm_withdrawn(row.sequence, &context).unwrap();
    inbox.confirm_withdrawn(row.sequence, &context).unwrap();
    assert!(matches!(
        inbox.confirm_presented_exact(row.sequence, &context),
        Err(InboxError::ReceiptTransition { .. })
    ));
    assert_eq!(phase(&inbox, row.sequence), DeliveryPhase::Withdrawn);
}

#[test]
fn explicit_null_context_remains_tracked_after_reopen() {
    let (_dir, rows, cursor, inbox) = inbox();
    let row = inbox.publish_tracked("unit provenance".into(), ()).unwrap();
    drop(inbox);
    let reopened = open_paths::<String, ()>(&rows, &cursor).unwrap();
    assert_eq!(
        lock_state(&reopened.state).pending[0].receipt_context,
        Some(())
    );
    assert!(reopened.legacy_pending_prefix().unwrap().is_empty());
    assert!(matches!(
        reopened.acknowledge(row.sequence),
        Err(InboxError::TrackedBarrier { .. })
    ));
}

#[test]
fn unresolved_count_capacity_never_evicts_a_pending_receipt() {
    let (_dir, _rows, _cursor, inbox) = tracked();
    for _ in 0..MAX_RETAINED_RECEIPTS {
        inbox
            .publish_tracked("pending".into(), "owner".into())
            .unwrap();
    }
    assert!(matches!(
        inbox.publish_tracked("overflow".into(), "owner".into()),
        Err(InboxError::ReceiptCapacity)
    ));
    assert_eq!(phase(&inbox, 1), DeliveryPhase::Accepted);
    assert_eq!(
        lock_state(&inbox.state).pending.len(),
        MAX_RETAINED_RECEIPTS
    );
}

#[test]
fn panicked_mutation_owner_requires_reopen_not_mutex_poison_recovery() {
    let (_dir, rows, cursor, inbox) = tracked();
    inbox
        .publish_tracked("pending".into(), "owner".into())
        .unwrap();
    // The panic payload isn't inspected; only the mutex-poisoning side effect matters.
    std::panic::catch_unwind(|| {
        let _state = inbox.state.lock().unwrap();
        panic!("interrupted mutation");
    })
    .ok();
    assert!(matches!(
        inbox.publish("new".into()),
        Err(InboxError::Poisoned)
    ));
    drop(inbox);
    let reopened = open_paths::<String, String>(&rows, &cursor).unwrap();
    assert_eq!(lock_state(&reopened.state).pending.len(), 1);
}

#[test]
fn legacy_pending_cannot_expose_tracked_payload_before_or_after_restart() {
    let (_dir, rows, cursor, inbox) = tracked();
    let before = inbox.publish("before".into()).unwrap();
    let row = inbox
        .publish_tracked("notification".into(), "owner".into())
        .unwrap();
    assert!(
        matches!(inbox.pending(), Err(InboxError::TrackedBarrier { sequence }) if sequence == row.sequence)
    );
    assert_eq!(inbox.legacy_pending_prefix().unwrap(), vec![before.clone()]);
    inbox.acknowledge(before.sequence).unwrap();
    drop(inbox.begin_tracked_delivery(row.sequence).unwrap());
    drop(inbox);
    let reopened = open_paths::<String, String>(&rows, &cursor).unwrap();
    assert!(
        matches!(reopened.pending(), Err(InboxError::TrackedBarrier { sequence }) if sequence == row.sequence)
    );
    assert!(reopened.legacy_pending_prefix().unwrap().is_empty());
    assert_eq!(phase(&reopened, row.sequence), DeliveryPhase::Unconfirmed);
    assert!(reopened.begin_tracked_delivery(row.sequence).is_err());
}

#[cfg(target_os = "linux")]
#[path = "strict_faults.rs"]
mod strict_faults;

#[test]
fn redelivery_keeps_payload_and_provenance_and_fences_the_retired_sequence() {
    let (_dir, rows, cursor, inbox) = tracked();
    let context: String = "run-a/inbox/actor-7.1".into();
    let stuck = inbox
        .publish_tracked("fenced message".into(), context.clone())
        .unwrap();
    let later = inbox
        .publish_tracked("later message".into(), context.clone())
        .unwrap();
    inbox
        .begin_tracked_delivery(stuck.sequence)
        .unwrap()
        .unconfirmed()
        .unwrap();
    assert!(matches!(
        inbox.redeliver_withdrawn(later.sequence, &context, false),
        Err(InboxError::ReceiptTransition { .. })
    ));
    assert!(matches!(
        inbox.redeliver_withdrawn(stuck.sequence, &"other".into(), false),
        Err(InboxError::ReceiptContextMismatch { .. })
    ));

    let redelivered = inbox
        .redeliver_withdrawn(stuck.sequence, &context, true)
        .unwrap();
    assert_eq!(redelivered.sequence, 3);
    assert_eq!(redelivered.payload, "fenced message");
    assert_eq!(redelivered.receipt_context.as_ref(), Some(&context));
    assert_eq!(
        redelivered.redelivery,
        Some(Redelivery {
            of: stuck.sequence,
            possibly_seen: true,
        })
    );
    assert_eq!(phase(&inbox, stuck.sequence), DeliveryPhase::Withdrawn);
    assert_eq!(phase(&inbox, redelivered.sequence), DeliveryPhase::Accepted);
    assert_eq!(inbox.cursor(), stuck.sequence);
    assert!(inbox.begin_tracked_delivery(stuck.sequence).is_err());
    assert!(inbox
        .redeliver_withdrawn(stuck.sequence, &context, true)
        .is_err());
    drop(inbox);

    let reopened = open_paths::<String, String>(&rows, &cursor).unwrap();
    assert_eq!(phase(&reopened, stuck.sequence), DeliveryPhase::Withdrawn);
    assert_eq!(reopened.cursor(), stuck.sequence);
    assert_eq!(
        reopened.front_pending().unwrap().unwrap().sequence,
        later.sequence
    );
    assert!(reopened.begin_tracked_delivery(stuck.sequence).is_err());
}

#[test]
fn redelivery_after_a_lost_retirement_write_does_not_queue_twice() {
    let (_dir, rows, cursor, inbox) = tracked();
    let context: String = "run-a/inbox/actor-7.1".into();
    let stuck = inbox
        .publish_tracked("fenced message".into(), context.clone())
        .unwrap();
    inbox
        .begin_tracked_delivery(stuck.sequence)
        .unwrap()
        .unconfirmed()
        .unwrap();
    // The replacement row reached the log; the retirement checkpoint did not.
    inbox
        .publish_inner(
            "fenced message".into(),
            None,
            Some(context.clone()),
            Some(Redelivery {
                of: stuck.sequence,
                possibly_seen: false,
            }),
        )
        .unwrap();
    drop(inbox);

    let reopened = open_paths::<String, String>(&rows, &cursor).unwrap();
    assert_eq!(phase(&reopened, stuck.sequence), DeliveryPhase::Unconfirmed);
    let redelivered = reopened
        .redeliver_withdrawn(stuck.sequence, &context, false)
        .unwrap();
    assert_eq!(redelivered.sequence, 2);
    assert_eq!(reopened.watermark(), 2);
    assert_eq!(phase(&reopened, stuck.sequence), DeliveryPhase::Withdrawn);
    assert_eq!(reopened.front_pending().unwrap().unwrap().sequence, 2);
}

#[path = "history_properties.rs"]
mod history_properties;

#[test]
fn tracked_once_accepts_out_of_order_distinct_events_and_deduplicates_after_compaction() {
    let (_dir, rows, cursor, inbox) = tracked();
    let later = inbox
        .publish_tracked_once("later event".into(), "subscription:2".into())
        .unwrap();
    let earlier = inbox
        .publish_tracked_once("earlier event".into(), "subscription:1".into())
        .unwrap();
    assert!(later.newly_published && earlier.newly_published);
    assert_ne!(later.sequence, earlier.sequence);
    for sequence in [later.sequence, earlier.sequence] {
        inbox
            .begin_tracked_delivery(sequence)
            .unwrap()
            .submitted()
            .unwrap();
        let context = if sequence == later.sequence {
            "subscription:2"
        } else {
            "subscription:1"
        }
        .to_string();
        inbox.confirm_presented_exact(sequence, &context).unwrap();
    }
    for n in 0..COMPACT_ACKNOWLEDGED_ROWS {
        let row = inbox.publish(format!("compact {n}")).unwrap();
        inbox.acknowledge(row.sequence).unwrap();
    }
    assert!(lock_state(&inbox.state).compacted_through >= earlier.sequence);
    drop(inbox);
    let inbox = open_paths::<String, String>(&rows, &cursor).unwrap();
    let repeated = inbox
        .publish_tracked_once("same immutable event".into(), "subscription:1".into())
        .unwrap();
    assert!(!repeated.newly_published);
    assert_eq!(repeated.sequence, earlier.sequence);
}

#[test]
fn concurrent_tracked_once_publications_append_one_row() {
    let (_dir, _rows, _cursor, inbox) = tracked();
    let inbox = std::sync::Arc::new(inbox);
    let barrier = std::sync::Arc::new(std::sync::Barrier::new(3));
    let workers = (0..2)
        .map(|_| {
            let inbox = inbox.clone();
            let barrier = barrier.clone();
            std::thread::spawn(move || {
                barrier.wait();
                inbox
                    .publish_tracked_once("event".into(), "exact event".into())
                    .unwrap()
            })
        })
        .collect::<Vec<_>>();
    barrier.wait();
    let publications = workers
        .into_iter()
        .map(|worker| worker.join().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(publications[0].sequence, publications[1].sequence);
    assert_eq!(
        publications
            .iter()
            .filter(|publication| publication.newly_published)
            .count(),
        1
    );
    assert_eq!(lock_state(&inbox.state).pending.len(), 1);
}

#[test]
fn tracked_once_uncertain_append_is_fenced_until_reopen_reconciles_the_exact_event() {
    let (_dir, rows, cursor, inbox) = tracked();
    *lock(&inbox.fault) = Some(FaultPoint::AfterAppend);
    assert!(matches!(
        inbox.publish_tracked_once("event".into(), "exact event".into()),
        Err(InboxError::UncertainWrite { .. })
    ));
    assert!(matches!(
        inbox.publish_tracked_once("event".into(), "exact event".into()),
        Err(InboxError::Poisoned)
    ));
    drop(inbox);
    let inbox = open_paths::<String, String>(&rows, &cursor).unwrap();
    let publication = inbox
        .publish_tracked_once("event".into(), "exact event".into())
        .unwrap();
    assert_eq!(publication.sequence, 1);
    assert!(!publication.newly_published);
    assert_eq!(lock_state(&inbox.state).pending.len(), 1);
}
