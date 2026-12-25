//! Real-git acceptance tests for the owning submission observation.

use exomonad_worktree::git::inspect;
use exomonad_worktree::testing::TestRepo;
use exomonad_worktree::{
    HeadState, InProgressKind, SubmissionObservation, WorktreeError, WorktreeHandle,
    WorktreeManager, WorktreeSpec,
};

use crate::{manager_over, repository_state};

fn observe_without_mutation(
    repo: &TestRepo,
    manager: &WorktreeManager,
    handle: &WorktreeHandle,
) -> SubmissionObservation {
    let worker = || repository_state(repo.git(), handle.cwd());
    let source = || repository_state(repo.git(), repo.path());
    let worker_before = worker();
    let source_before = source();
    let observed = manager
        .observe_submission(handle)
        .expect("observe submission");
    assert_eq!(worker(), worker_before, "observation mutated the worker");
    assert_eq!(
        source(),
        source_before,
        "observation mutated the source or shared refs"
    );
    observed
}

#[test]
fn in_progress_operation_is_part_of_the_same_observation() {
    let repo = TestRepo::init().expect("init");
    repo.writer()
        .commit_file("base.txt", "base", "base")
        .expect("base commit");
    let storage = tempfile::TempDir::new().expect("storage");
    let manager = manager_over(&repo, storage.path());
    let handle = manager
        .create(&WorktreeSpec::from_current_repository("worker"))
        .expect("create worktree");
    let git_dir = inspect::git_dir(repo.git(), handle.cwd()).unwrap();
    std::fs::write(git_dir.join("MERGE_HEAD"), handle.source_head().as_str())
        .expect("write merge marker");

    let observed = observe_without_mutation(&repo, &manager, &handle);

    assert_eq!(
        observed.working_state.operation,
        Some(InProgressKind::Merge)
    );
    assert_eq!(
        std::fs::read_to_string(git_dir.join("MERGE_HEAD")).expect("MERGE_HEAD retained"),
        handle.source_head().as_str()
    );
}

#[test]
fn clean_branch_observation_carries_base_and_fresh_submitted_head() {
    let repo = TestRepo::init().expect("init");
    repo.writer()
        .commit_file("base.txt", "base", "base")
        .expect("base commit");
    let storage = tempfile::TempDir::new().expect("storage");
    let manager = manager_over(&repo, storage.path());
    let handle = manager
        .create(&WorktreeSpec::from_current_repository("worker"))
        .expect("create worktree");
    let base = handle.source_head().clone();
    let submitted = repo
        .writer_at(handle.cwd())
        .commit_file("answer.txt", "done", "candidate")
        .expect("candidate commit");

    let local = "refs/worktree/submission";
    repo.git()
        .try_run(handle.cwd(), &["update-ref", local, submitted.as_str()])
        .expect("worker-only ref");
    assert_eq!(
        repository_state(repo.git(), handle.cwd())
            .refs
            .get(local)
            .map(String::as_str),
        Some(submitted.as_str())
    );
    assert!(!repository_state(repo.git(), repo.path())
        .refs
        .contains_key(local));

    let observed = observe_without_mutation(&repo, &manager, &handle);

    assert_eq!(observed.worktree_id, *handle.id());
    assert_eq!(observed.base_head, base);
    assert_eq!(
        observed.submitted_head,
        HeadState::OnBranch {
            branch: handle.branch().expect("managed branch").clone(),
            oid: submitted,
        }
    );
    assert!(observed.working_state.changes.is_clean());
    assert_eq!(observed.working_state.operation, None);
    assert_eq!(repo.writer().head().expect("source head"), base);
    assert!(!repo.path().join("answer.txt").exists());
}

#[test]
fn detached_and_dirty_state_are_reported_truthfully() {
    let repo = TestRepo::init().expect("init");
    repo.writer()
        .commit_file("tracked.txt", "base", "base")
        .expect("base commit");
    let storage = tempfile::TempDir::new().expect("storage");
    let manager = manager_over(&repo, storage.path());
    let handle = manager
        .create(&WorktreeSpec::from_current_repository("worker"))
        .expect("create worktree");
    let git = repo.git();
    git.try_run(handle.cwd(), &["checkout", "--detach", "-q"])
        .expect("detach");
    let writer = repo.writer_at(handle.cwd());
    writer
        .write_file("tracked.txt", "unstaged")
        .expect("modify tracked");
    writer
        .write_file("staged.txt", "staged")
        .expect("write staged");
    writer.stage("staged.txt").expect("stage");
    writer
        .write_file("untracked.txt", "untracked")
        .expect("write untracked");

    let observed = observe_without_mutation(&repo, &manager, &handle);

    let oid = manager.worktree_head(&handle).expect("head");
    assert_eq!(observed.submitted_head, HeadState::Detached { oid });
    assert_eq!(observed.working_state.changes.staged, ["staged.txt"]);
    assert_eq!(observed.working_state.changes.unstaged, ["tracked.txt"]);
    assert_eq!(observed.working_state.changes.untracked, ["untracked.txt"]);
}

#[test]
fn a_removed_checkout_is_lost_not_an_empty_observation() {
    let repo = TestRepo::init().expect("init");
    repo.writer()
        .commit_file("base.txt", "base", "base")
        .expect("base commit");
    let storage = tempfile::TempDir::new().expect("storage");
    let manager = manager_over(&repo, storage.path());
    let handle = manager
        .create(&WorktreeSpec::from_current_repository("worker"))
        .expect("create worktree");
    std::fs::remove_dir_all(handle.cwd()).expect("remove checkout");

    assert_eq!(
        manager.observe_submission(&handle),
        Err(WorktreeError::WorktreeLost(handle.id().clone()))
    );
}

#[test]
fn submission_sample_returns_exact_utf8_committed_paths_for_unusual_names() {
    let repo = TestRepo::init().expect("init");
    repo.writer()
        .commit_file("base.txt", "base", "base")
        .expect("base commit");
    let storage = tempfile::TempDir::new().expect("storage");
    let manager = manager_over(&repo, storage.path());
    let handle = manager
        .create(&WorktreeSpec::from_current_repository("worker"))
        .expect("create worktree");
    let odd = "odd dir/雪\n\t\"quote\"\\back";
    repo.writer_at(handle.cwd())
        .commit_file(odd, "bytes", "odd path")
        .expect("commit odd path");

    let observed = manager
        .observe_submission(&handle)
        .expect("observe submission");

    assert_eq!(observed.committed_paths, vec![odd.to_owned()]);
}

#[test]
fn submission_sample_refuses_non_utf8_committed_paths_instead_of_aliasing() {
    use std::os::unix::ffi::OsStrExt;

    let repo = TestRepo::init().expect("init");
    repo.writer()
        .commit_file("base.txt", "base", "base")
        .expect("base commit");
    let storage = tempfile::TempDir::new().expect("storage");
    let manager = manager_over(&repo, storage.path());
    let handle = manager
        .create(&WorktreeSpec::from_current_repository("worker"))
        .expect("create worktree");
    let bad_name = std::ffi::OsStr::from_bytes(b"bad-\xff.txt");
    repo.writer_at(handle.cwd())
        .commit_file("bad-\u{fffd}.txt", "valid", "distinct UTF-8 path")
        .unwrap();
    repo.writer_at(handle.cwd())
        .commit_file(bad_name, "bytes", "invalid UTF-8 path")
        .unwrap();

    let error = manager
        .observe_submission(&handle)
        .expect_err("must refuse non-UTF-8 path");
    assert!(
        matches!(error, WorktreeError::StorageFailure { .. }),
        "got {error:?}"
    );
}
