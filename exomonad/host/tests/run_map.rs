//! Artifact reader behavior through the normal public host library.

use exomonad_host::run_map::{read_run, Evidence, Limits};
use std::fs;
#[cfg(target_pointer_width = "64")]
use std::{io, path::Path};

#[test]
fn partial_map_preserves_unbound_actor_and_rejects_torn_tail() {
    let dir = tempfile::tempdir().unwrap();
    let actor = dir.path().join("9-1");
    fs::create_dir(&actor).unwrap();
    fs::write(
        actor.join("inbox.jsonl"),
        b"{\"sequence\":1,\"payload\":{\"type\":\"childExited\"}}\n{\"payload\":",
    )
    .unwrap();
    let report = read_run(dir.path(), Limits::default()).unwrap();
    assert_eq!(report.actors.len(), 1);
    assert!(matches!(
        report.actors[0].provider_thread,
        Evidence::Unknown { .. }
    ));
    assert_eq!(report.actors[0].events.len(), 1);
    assert!(report
        .diagnostics
        .iter()
        .any(|entry| entry.contains("incomplete tail")));
    assert!(matches!(report.usage, Evidence::Unknown { .. }));
}
#[test]
fn partial_map_bounds_oversized_input_and_directory_count() {
    let dir = tempfile::tempdir().unwrap();
    let actor = dir.path().join("1-1");
    fs::create_dir(&actor).unwrap();
    fs::write(actor.join("inbox.jsonl"), [b'x'; 100]).unwrap();
    let report = read_run(
        dir.path(),
        Limits {
            bytes_per_record: 16,
            ..Limits::default()
        },
    )
    .unwrap();
    assert!(report.actors[0].events.is_empty());
    assert!(report.diagnostics[0].contains("oversized"));
    let report = read_run(
        dir.path(),
        Limits {
            actors: 0,
            ..Limits::default()
        },
    )
    .unwrap();
    assert!(report.actors.is_empty());
    assert!(!report.diagnostics.is_empty());
}

#[test]
fn partial_map_keeps_actors_after_local_read_failure() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir_all(dir.path().join("1-1/inbox.jsonl")).unwrap();
    fs::create_dir_all(dir.path().join("2-1")).unwrap();
    fs::write(
        dir.path().join("2-1/inbox.jsonl"),
        b"{\"sequence\":1,\"payload\":{\"type\":\"childExited\"}}\n",
    )
    .unwrap();
    for records_per_actor in [0, 10] {
        let report = read_run(
            dir.path(),
            Limits {
                records_per_actor,
                ..Limits::default()
            },
        )
        .unwrap();
        assert_eq!(report.actors.len(), 2);
        assert!(report.actors[0].events.is_empty());
        assert_eq!(
            report.actors[1].events.len(),
            usize::from(records_per_actor > 0)
        );
        assert!(report
            .diagnostics
            .iter()
            .any(|d| d.contains("1-1/inbox.jsonl")));
    }
    assert!(read_run(&dir.path().join("missing-root"), Limits::default()).is_err());
}
#[test]
fn partial_map_actor_selection_is_creation_order_independent() {
    let mut selected = Vec::new();
    for order in [[9, 1, 5, 2], [2, 5, 1, 9]] {
        let dir = tempfile::tempdir().unwrap();
        for actor in order {
            fs::create_dir(dir.path().join(format!("{actor}-1"))).unwrap();
        }
        let report = read_run(
            dir.path(),
            Limits {
                actors: 2,
                ..Limits::default()
            },
        )
        .unwrap();
        selected.push(
            report
                .actors
                .iter()
                .map(|a| (a.actor, a.incarnation))
                .collect::<Vec<_>>(),
        );
        assert!(report
            .diagnostics
            .iter()
            .any(|d| d.contains("2 directories omitted")));
    }
    assert_eq!(selected[0], vec![(1, 1), (2, 1)]);
    assert_eq!(selected[0], selected[1]);
}
#[test]
#[cfg(target_pointer_width = "64")]
fn partial_map_rejects_overflowing_byte_limit_at_entry() {
    let error = read_run(
        Path::new("not-read"),
        Limits {
            bytes_per_record: usize::MAX,
            ..Limits::default()
        },
    )
    .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
}
