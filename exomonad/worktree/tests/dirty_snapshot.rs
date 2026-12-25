//! Dirty-snapshot tests, including the untouched-source invariant.
//!
//! Every test here runs against a REAL temporary repository built by
//! [`exomonad_worktree::testing::TestRepo`] and driven by its scripted writer;
//! there is no mock of git.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use tidepool_atomic_write::DirectoryAnchor;

use exomonad_worktree::snapshot::{snapshot_source, SnapshotReceipt};
use exomonad_worktree::testing::{fingerprint, TestRepo};
use exomonad_worktree::{
    GitCli, InProgressKind, WorktreeError, WorktreeId, EXOMONAD_SNAPSHOT_REF_PREFIX,
};

use crate::{manager_over, repository_state, RepositoryState};

#[cfg(unix)]
fn set_executable(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let mut perms = std::fs::metadata(path).expect("stat").permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(path, perms).expect("chmod +x");
}

/// A deliberately messy source: a staged edit, an unstaged edit to a
/// different tracked file, an untracked file, an ignored file, a tracked file
/// whose executable bit was flipped without a content change, and a CLEAN
/// submodule whose checked-out commit has moved past what the superproject
/// recorded (a legitimate gitlink bump, not dirtiness).
fn build_messy_repo() -> TestRepo {
    let inner = TestRepo::init().expect("init inner (submodule source)");
    inner
        .writer()
        .commit_file("inner.txt", "one\n", "inner init")
        .expect("inner init commit");

    let repo = TestRepo::init().expect("init outer");
    let w = repo.writer();
    w.commit_file("tracked.txt", "original\n", "init")
        .expect("c1");
    w.commit_file("other.txt", "original other\n", "c2")
        .expect("c2");
    w.write_file(".gitignore", "ignored.txt\n")
        .expect("write .gitignore");
    w.stage(".gitignore").expect("stage .gitignore");
    repo.git()
        .try_run(repo.path(), &["commit", "-q", "-m", "gitignore"])
        .expect("commit .gitignore");
    w.commit_file("exec.txt", "#!/bin/sh\necho hi\n", "add exec.txt")
        .expect("commit exec.txt");

    add_submodule(&repo, &inner, "sub", "sub");
    repo.git()
        .try_run(repo.path(), &["commit", "-q", "-m", "add submodule"])
        .expect("commit submodule addition");

    // Advance the submodule's OWN checkout to a new, still-clean commit — a
    // clean gitlink bump. The submodule's working tree and index end clean
    // because `commit_file` writes, stages, and commits in one go.
    repo.writer_at(repo.path().join("sub"))
        .commit_file("inner.txt", "one\ntwo\n", "inner advance")
        .expect("advance submodule checkout");

    // Now make the source messy on top of that.
    w.write_file("tracked.txt", "staged edit\n")
        .expect("write tracked.txt");
    w.stage("tracked.txt").expect("stage tracked.txt");
    w.write_file("other.txt", "original other\nunstaged edit\n")
        .expect("write other.txt");
    w.write_file("untracked.txt", "brand new\n")
        .expect("write untracked.txt");
    w.write_file("ignored.txt", "must never be captured\n")
        .expect("write ignored.txt");
    #[cfg(unix)]
    set_executable(&repo.path().join("exec.txt"));

    // `inner`'s objects were cloned into `sub` at `submodule add` time; it is
    // not needed after that.
    drop(inner);
    repo
}

#[track_caller]
fn assert_only_snapshot_added(repo: &TestRepo, before: RepositoryState, receipt: &SnapshotReceipt) {
    let after = repository_state(repo.git(), repo.path());
    assert_eq!(after.checkout, before.checkout);
    assert_eq!(after.branches, before.branches);
    let mut expected_refs = before.refs;
    assert!(
        expected_refs
            .insert(
                receipt.snapshot_ref.as_str().to_owned(),
                receipt.snapshot_commit.as_str().to_owned(),
            )
            .is_none(),
        "a snapshot must issue a new ref"
    );
    assert_eq!(
        after.refs, expected_refs,
        "only the issued snapshot ref may change"
    );
}

#[test]
fn dirty_source_untouched_after_snapshot() {
    let repo = build_messy_repo();
    let before = repository_state(repo.git(), repo.path());

    let temp_index_dir = tempfile::TempDir::new().expect("temp index dir");
    let worktree_id = WorktreeId::from_raw("w-messy");
    let receipt = snapshot_source(repo.git(), repo.path(), &worktree_id, temp_index_dir.path())
        .expect("snapshot succeeds against a dirty, non-conflicted, submodule-clean source");
    assert_only_snapshot_added(&repo, before, &receipt);

    // Ignored files: still ignored, still present, NOT captured.
    assert!(
        repo.path().join("ignored.txt").exists(),
        "ignored.txt must still be present in the source"
    );
    assert!(
        repo.git()
            .run(repo.path(), &["check-ignore", "ignored.txt"])
            .is_ok(),
        "ignored.txt must still be ignored by git"
    );
    assert!(
        !receipt.captured_paths.iter().any(|p| p == "ignored.txt"),
        "ignored.txt must not appear in captured_paths: {:?}",
        receipt.captured_paths
    );

    for expected in [
        "tracked.txt",
        "other.txt",
        "untracked.txt",
        "exec.txt",
        "sub",
    ] {
        assert!(
            receipt.captured_paths.iter().any(|p| p == expected),
            "expected {expected} to be captured, got {:?}",
            receipt.captured_paths
        );
    }
    assert_eq!(
        receipt.captured_paths,
        {
            let mut sorted = receipt.captured_paths.clone();
            sorted.sort();
            sorted.dedup();
            sorted
        },
        "captured_paths must be sorted and deduplicated"
    );
}

#[test]
fn snapshot_commit_content_matches_captured_working_tree() {
    let repo = build_messy_repo();
    let temp_index_dir = tempfile::TempDir::new().expect("temp index dir");
    let worktree_id = WorktreeId::from_raw("w-content");
    let receipt = snapshot_source(repo.git(), repo.path(), &worktree_id, temp_index_dir.path())
        .expect("snapshot succeeds");

    let scratch = tempfile::TempDir::new().expect("scratch dir");
    repo.git()
        .try_run(
            repo.path(),
            &[
                "worktree",
                "add",
                "--detach",
                scratch.path().to_str().expect("scratch path is utf8"),
                receipt.snapshot_commit.as_str(),
            ],
        )
        .expect("check out the snapshot commit into a scratch worktree");

    let source_fp = fingerprint::working_tree(repo.path());
    let scratch_fp = fingerprint::working_tree(scratch.path());

    // `sub` is a gitlink, not a regular file — the fingerprint only walks
    // regular files, so its content is verified separately below.
    for path in receipt
        .captured_paths
        .iter()
        .filter(|p| p.as_str() != "sub")
    {
        let (source_bytes, source_mode) = &source_fp[path];
        let (saved_bytes, saved_mode) = &scratch_fp[path];
        assert_eq!(source_bytes, saved_bytes, "snapshot bytes for {path}");
        // Git records the owner execute bit for regular files. The checkout
        // applies the local umask to group and other permissions.
        assert_eq!(
            source_mode & 0o100,
            saved_mode & 0o100,
            "snapshot executable bit for {path}"
        );
    }

    let submodule_head = repo
        .git()
        .try_run(&repo.path().join("sub"), &["rev-parse", "HEAD"])
        .expect("submodule HEAD")
        .trimmed()
        .to_string();
    let ls_tree = repo
        .git()
        .try_run(
            repo.path(),
            &["ls-tree", receipt.snapshot_commit.as_str(), "--", "sub"],
        )
        .expect("ls-tree sub")
        .stdout;
    assert!(
        ls_tree.contains(&submodule_head),
        "the snapshot's gitlink for sub must point at the submodule's checked-out commit \
         {submodule_head}, got: {ls_tree}"
    );

    assert!(
        !scratch_fp.contains_key("ignored.txt"),
        "ignored.txt must be absent from the snapshot checkout"
    );
}

#[test]
fn snapshot_ref_lives_outside_refs_heads_and_never_in_branch_list() {
    let repo = build_messy_repo();
    let temp_index_dir = tempfile::TempDir::new().expect("temp index dir");
    let worktree_id = WorktreeId::from_raw("w-ref-namespace");
    let receipt = snapshot_source(repo.git(), repo.path(), &worktree_id, temp_index_dir.path())
        .expect("snapshot succeeds");

    assert!(
        receipt
            .snapshot_ref
            .as_str()
            .starts_with(EXOMONAD_SNAPSHOT_REF_PREFIX),
        "snapshot ref must live under {EXOMONAD_SNAPSHOT_REF_PREFIX}: {}",
        receipt.snapshot_ref.as_str()
    );
    assert!(
        !receipt.snapshot_ref.as_str().starts_with("refs/heads/"),
        "snapshot ref must not be a branch ref: {}",
        receipt.snapshot_ref.as_str()
    );

    let branch_list = repo
        .git()
        .try_run(repo.path(), &["branch", "--list"])
        .expect("branch --list")
        .stdout;
    assert!(
        !branch_list.contains(worktree_id.as_str()),
        "the snapshot must never appear in `git branch --list`: {branch_list}"
    );

    let reachable_from_heads = repo
        .git()
        .try_run(
            repo.path(),
            &[
                "branch",
                "--list",
                "--contains",
                receipt.snapshot_commit.as_str(),
            ],
        )
        .expect("branch --contains");
    assert!(
        reachable_from_heads.stdout.trim().is_empty(),
        "the snapshot commit must not be reachable from any branch: {}",
        reachable_from_heads.stdout
    );
}

#[test]
fn refuses_when_source_is_mid_merge_and_leaves_it_untouched() {
    let repo = TestRepo::init().expect("init");
    let w = repo.writer();
    w.commit_file("f.txt", "base\n", "base")
        .expect("base commit");
    w.checkout_new_branch("feature").expect("branch feature");
    w.commit_file("f.txt", "feature change\n", "feature commit")
        .expect("feature commit");
    w.checkout("main").expect("checkout main");
    w.commit_file("f.txt", "main change\n", "main commit")
        .expect("main commit");
    // Expected to fail with a conflict; that's the fixture state this test needs.
    repo.git()
        .run(repo.path(), &["merge", "--no-edit", "feature"])
        .ok();
    assert!(
        repo.path().join(".git").join("MERGE_HEAD").exists(),
        "test setup must actually produce a conflicted, in-progress merge"
    );

    let before = repository_state(repo.git(), repo.path());
    let temp_index_dir = tempfile::TempDir::new().expect("temp index dir");
    let worktree_id = WorktreeId::from_raw("w-merge");
    let err = snapshot_source(repo.git(), repo.path(), &worktree_id, temp_index_dir.path())
        .expect_err("a mid-merge source must be refused");
    assert_eq!(
        err,
        WorktreeError::SourceOperationInProgress(InProgressKind::Merge)
    );

    let after = repository_state(repo.git(), repo.path());
    assert_eq!(before, after);
}

#[test]
fn refuses_when_source_is_mid_rebase_and_leaves_it_untouched() {
    let repo = TestRepo::init().expect("init");
    let w = repo.writer();
    w.commit_file("f.txt", "base\n", "base")
        .expect("base commit");
    w.checkout_new_branch("feature").expect("branch feature");
    w.commit_file("f.txt", "feature change\n", "feature commit")
        .expect("feature commit");
    w.checkout("main").expect("checkout main");
    w.commit_file("f.txt", "main change\n", "main commit")
        .expect("main commit");
    w.checkout("feature").expect("checkout feature");
    // Expected to fail with a conflict; that's the fixture state this test needs.
    w.rebase_onto("main").ok();
    assert!(
        repo.path().join(".git").join("rebase-apply").exists()
            || repo.path().join(".git").join("rebase-merge").exists(),
        "test setup must actually produce a conflicted, in-progress rebase"
    );

    let before = repository_state(repo.git(), repo.path());
    let temp_index_dir = tempfile::TempDir::new().expect("temp index dir");
    let worktree_id = WorktreeId::from_raw("w-rebase");
    let err = snapshot_source(repo.git(), repo.path(), &worktree_id, temp_index_dir.path())
        .expect_err("a mid-rebase source must be refused");
    assert_eq!(
        err,
        WorktreeError::SourceOperationInProgress(InProgressKind::Rebase)
    );

    let after = repository_state(repo.git(), repo.path());
    assert_eq!(before, after);
}

#[test]
fn refuses_dirty_submodule_and_leaves_source_untouched() {
    let repo = build_messy_repo();
    // Dirty the submodule's OWN working tree, beyond its already-clean
    // gitlink bump — uncommitted content inside the submodule itself.
    std::fs::write(
        repo.path().join("sub").join("inner.txt"),
        "dirtied in place\n",
    )
    .expect("dirty submodule content");

    let before = repository_state(repo.git(), repo.path());
    let temp_index_dir = tempfile::TempDir::new().expect("temp index dir");
    let worktree_id = WorktreeId::from_raw("w-dirty-submodule");
    let err = snapshot_source(repo.git(), repo.path(), &worktree_id, temp_index_dir.path())
        .expect_err("a dirty submodule must be refused");
    match err {
        WorktreeError::DirtySubmoduleUnsupported(path) => {
            assert_eq!(path, PathBuf::from("sub"));
        }
        other => panic!("expected DirtySubmoduleUnsupported, got {other:?}"),
    }

    let after = repository_state(repo.git(), repo.path());
    assert_eq!(before, after);
}

/// `GIT_INDEX_FILE` routes git's own read/write to `temp_index_path` — a
/// non-UTF-8 `temp_index_dir` (raw bytes, unix-only) must be refused as a
/// typed `StorageFailure` here, at the point the path is about to become
/// text handed to git, rather than silently mangled into pointing git at
/// the wrong (or no) file.
#[cfg(unix)]
#[test]
fn refuses_non_utf8_temp_index_dir_and_leaves_source_untouched() {
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;

    let repo = TestRepo::init().expect("init");
    repo.writer()
        .commit_file("f.txt", "base\n", "base commit")
        .expect("base commit");

    let before = repository_state(repo.git(), repo.path());
    let parent = tempfile::TempDir::new().expect("temp parent dir");
    // `0x80` alone is not a valid UTF-8 lead byte.
    let bad_name = OsString::from_vec(vec![b'i', b'd', 0x80, b'x']);
    let temp_index_dir = parent.path().join(PathBuf::from(bad_name));

    let worktree_id = WorktreeId::from_raw("w-nonutf8");
    let err = snapshot_source(repo.git(), repo.path(), &worktree_id, &temp_index_dir)
        .expect_err("a non-UTF-8 temp index dir must be refused, not silently mangled");
    match err {
        WorktreeError::StorageFailure { detail, .. } => {
            assert!(detail.contains("UTF-8"), "{detail}");
        }
        other => panic!("expected StorageFailure, got {other:?}"),
    }

    let after = repository_state(repo.git(), repo.path());
    assert_eq!(before, after);
}

/// Dirty capture through the PRODUCTION path (`WorktreeManager::create` with
/// `allowDirtySnapshot`), not `snapshot_source` handed a pre-made temp dir.
/// The manager derives its temp-index dir under `worktree_root` and nothing
/// pre-creates it — this test is red if `snapshot_source` assumes the dir
/// exists (git creates the index FILE, never its parent directories).
#[test]
fn manager_level_dirty_create_captures_through_a_nonexistent_index_dir() {
    use exomonad_worktree::{
        DirtyPolicy, WorktreeManager, WorktreeRegistry, WorktreeSource, WorktreeSpec,
    };

    let repo = TestRepo::init().expect("init");
    repo.writer()
        .commit_file("tracked.txt", "committed\n", "first")
        .expect("commit");
    std::fs::write(repo.path().join("tracked.txt"), "dirtied\n").expect("dirty the tree");

    let base = tempfile::TempDir::new().expect("tempdir");
    let base_anchor = DirectoryAnchor::open_existing(base.path()).unwrap();
    let registry = WorktreeRegistry::open(&base_anchor, "registry").expect("open registry");
    let manager = WorktreeManager::new(
        GitCli::new(),
        registry,
        base.path().join("worktrees"),
        repo.path(),
    );

    let before = repository_state(repo.git(), repo.path());
    let handle = manager
        .create(&WorktreeSpec {
            source: WorktreeSource::CurrentRepository,
            label: "dirty-capture".to_string(),
            dirty_policy: DirtyPolicy::AllowDirtySnapshot,
        })
        .expect("dirty create must succeed through the manager-owned index dir");
    assert!(
        handle.receipt().snapshot_ref.is_some(),
        "a dirty source must yield a snapshot ref"
    );
    let after = repository_state(repo.git(), repo.path());
    assert_eq!(
        before.checkout, after.checkout,
        "the manager changed its source checkout"
    );
    let mut expected = before.refs;
    let receipt = handle.receipt();
    for name in [
        receipt.snapshot_ref.as_ref().unwrap().as_str().to_owned(),
        format!("refs/heads/{}", handle.branch().unwrap().as_str()),
    ] {
        assert!(expected
            .insert(name, receipt.source_head.as_str().to_owned())
            .is_none());
    }
    assert_eq!(
        after.refs, expected,
        "only the snapshot and child branch may be added"
    );
    assert_eq!(
        std::fs::read(repo.path().join("tracked.txt")).expect("read back"),
        b"dirtied\n",
        "working-tree bytes changed"
    );
}

/// Pins the currently-unpinned tolerance flagged by an external type review on
/// 2026-08-17: `WorktreeSource::Ref` resolves a named ref via `rev-parse` and never
/// consults `spec.dirty_policy` at all. This is correct as far as it goes — a
/// named ref is already-committed content, so there is nothing uncommitted to
/// snapshot — but the TYPE nevertheless permits the pair
/// `(Ref, AllowDirtySnapshot)`, so a caller can ask for a dirty-snapshot
/// opt-in against a ref source and silently not get one. This test pins
/// TODAY's behavior (the pair is accepted and produces identical results
/// under both policies); the follow-on lane that makes the pair
/// unrepresentable is expected to CHANGE this test in the same commit as the
/// fix, not to leave it standing.
///
/// Contrast: the same dirty repository through
/// `WorktreeSource::CurrentRepository` + `AllowDirtySnapshot` DOES produce
/// `snapshot_ref: Some(..)` — see
/// `manager_level_dirty_create_captures_through_a_nonexistent_index_dir`
/// above.
#[test]
fn ref_source_ignores_dirty_policy_and_never_snapshots() {
    use exomonad_worktree::{
        DirtyPolicy, GitRef, WorktreeManager, WorktreeRegistry, WorktreeSource, WorktreeSpec,
    };

    let repo = TestRepo::init().expect("init");
    repo.writer()
        .commit_file("tracked.txt", "committed\n", "first")
        .expect("commit");
    let seed_commit = repo
        .git()
        .try_run(repo.path(), &["rev-parse", "HEAD"])
        .expect("rev-parse HEAD")
        .trimmed()
        .to_string();
    // Dirty the working tree AFTER recording the seed commit, so the ref
    // being resolved is unambiguously already-committed content distinct
    // from the uncommitted mess sitting on top of it.
    std::fs::write(repo.path().join("tracked.txt"), "dirtied\n").expect("dirty the tree");

    let run_with_policy = |policy: DirtyPolicy, label: &str| {
        let base = tempfile::TempDir::new().expect("tempdir");
        let base_anchor = DirectoryAnchor::open_existing(base.path()).unwrap();
        let registry = WorktreeRegistry::open(&base_anchor, "registry").expect("open registry");
        let manager = WorktreeManager::new(
            GitCli::new(),
            registry,
            base.path().join("worktrees"),
            repo.path(),
        );
        // The returned handle owns a plain-data receipt (already copied out
        // of the registry), so `base` dropping here and reclaiming the
        // worktree directory does not affect anything asserted below.
        manager
            .create(&WorktreeSpec {
                source: WorktreeSource::Ref(GitRef::from_raw("main")),
                label: label.to_string(),
                dirty_policy: policy,
            })
            .expect("ref-source create must succeed regardless of dirty_policy")
    };

    let under_require_clean = run_with_policy(DirtyPolicy::RequireClean, "ref-require-clean");
    let under_allow_dirty = run_with_policy(DirtyPolicy::AllowDirtySnapshot, "ref-allow-dirty");

    for (label, handle) in [
        ("RequireClean", &under_require_clean),
        ("AllowDirtySnapshot", &under_allow_dirty),
    ] {
        assert_eq!(
            handle.receipt().source_head.as_str(),
            seed_commit,
            "{label}: a ref source must seed at the ref's commit"
        );
        // The load-bearing assertion: despite AllowDirtySnapshot being
        // requested, a ref source never takes a snapshot, because a named
        // ref has nothing uncommitted to snapshot in the first place.
        assert_eq!(
            handle.receipt().snapshot_ref,
            None,
            "{label}: a ref source must never record a snapshot_ref"
        );
    }
}

/// A staged rename (`git mv`) must not resurrect the OLD path in the snapshot:
/// `read-tree HEAD` seeds the temp index with the old path, and only staging
/// the rename's BOTH sides records the deletion. Pre-fix, the porcelain parser
/// consumed the orig_path field for alignment but discarded it, so the
/// synthetic tree contained the renamed-away file alongside the new one.
#[test]
fn snapshot_of_a_staged_rename_drops_the_old_path() {
    let repo = TestRepo::init().expect("init");
    let w = repo.writer();
    w.commit_file("old_name.txt", "content\n", "init")
        .expect("c1");
    repo.git()
        .try_run(repo.path(), &["mv", "old_name.txt", "new_name.txt"])
        .expect("git mv");

    let temp_index_dir = tempfile::TempDir::new().expect("temp index dir");
    let receipt = snapshot_source(
        repo.git(),
        repo.path(),
        &WorktreeId::from_raw("w-rename"),
        temp_index_dir.path(),
    )
    .expect("snapshot succeeds");

    let tree = repo
        .git()
        .try_run(
            repo.path(),
            &[
                "ls-tree",
                "-r",
                "--name-only",
                receipt.snapshot_commit.as_str(),
            ],
        )
        .expect("ls-tree")
        .stdout;
    let names: Vec<&str> = tree.lines().collect();
    assert!(
        names.contains(&"new_name.txt"),
        "the rename's new path must be captured: {names:?}"
    );
    assert!(
        !names.contains(&"old_name.txt"),
        "the rename's old path must NOT survive into the snapshot: {names:?}"
    );
}

#[test]
fn snapshot_treats_discovered_paths_literally() {
    let repo = build_messy_repo();
    for name in [":(exclude)victim", "victim", "[literal].txt"] {
        std::fs::write(repo.path().join(name), name).unwrap();
    }
    let before = repository_state(repo.git(), repo.path());
    let scratch = tempfile::TempDir::new().unwrap();
    let receipt = snapshot_source(
        repo.git(),
        repo.path(),
        &WorktreeId::from_raw("literal-paths"),
        scratch.path(),
    )
    .unwrap();
    for name in [":(exclude)victim", "victim", "[literal].txt"] {
        let object = format!("{}:{name}", receipt.snapshot_commit.as_str());
        assert_eq!(
            repo.git()
                .try_run(repo.path(), &["show", &object])
                .unwrap()
                .stdout,
            name
        );
    }
    assert_only_snapshot_added(&repo, before, &receipt);
}

#[test]
#[cfg(unix)]
fn snapshot_refuses_invalid_utf8_aliases_before_any_mutation() {
    use std::ffi::{OsStr, OsString};
    use std::os::unix::ffi::OsStringExt;
    use std::os::unix::fs::MetadataExt;

    // The two names collapse to the same String under lossy decoding. Exercise
    // every classification, including ignored names that still cross the decoder.
    for classification in ["untracked", "staged", "unstaged", "ignored"] {
        let repo = TestRepo::init().unwrap();
        repo.writer().commit_file("seed", "seed", "seed").unwrap();
        let invalid = OsString::from_vec(b"bad-\xff".to_vec());
        let valid = "bad-\u{fffd}";
        assert_eq!(invalid.to_string_lossy(), valid);
        let write_pair = |contents| {
            std::fs::write(repo.path().join(&invalid), contents).unwrap();
            std::fs::write(repo.path().join(valid), "distinct valid file").unwrap();
        };
        if classification == "ignored" {
            repo.writer()
                .commit_file(".gitignore", "bad-*\n", "ignore")
                .unwrap();
        }
        write_pair("invalid file");
        if matches!(classification, "staged" | "unstaged") {
            repo.git()
                .try_run(
                    repo.path(),
                    &[
                        OsStr::new("add"),
                        OsStr::new("--"),
                        invalid.as_os_str(),
                        OsStr::new(valid),
                    ],
                )
                .unwrap();
        }
        if classification == "unstaged" {
            repo.git()
                .try_run(repo.path(), &["commit", "-qm", "raw paths"])
                .unwrap();
            write_pair("modified invalid file");
        }
        let files = || {
            std::fs::read_dir(repo.path())
                .unwrap()
                .map(|entry| {
                    let entry = entry.unwrap();
                    (entry.file_name(), entry.path())
                })
                .filter(|(name, _)| name != ".git")
                .map(|(name, path)| (name, std::fs::read(path).unwrap()))
                .collect::<BTreeMap<_, _>>()
        };
        let index_path = repo.path().join(".git/index");
        let before_index = std::fs::read(&index_path).unwrap();
        let before_metadata = std::fs::metadata(&index_path).unwrap();
        let before_files = files();
        let before_refs = repo.git().stdout_bytes(repo.path(), &["show-ref"]).unwrap();
        let before_objects = repo
            .git()
            .stdout_bytes(repo.path(), &["count-objects", "-v"])
            .unwrap();
        let scratch = tempfile::tempdir().unwrap();
        let index_dir = scratch.path().join("not-created");
        let error = snapshot_source(
            repo.git(),
            repo.path(),
            &WorktreeId::from_raw("invalid-utf8"),
            &index_dir,
        )
        .unwrap_err();
        assert!(
            matches!(&error, WorktreeError::StorageFailure { detail, .. } if detail.contains("not valid UTF-8")),
            "{classification}: {error}"
        );
        assert!(
            !index_dir.exists(),
            "refusal must precede temporary index creation"
        );
        assert_eq!(std::fs::read(&index_path).unwrap(), before_index);
        let after_metadata = std::fs::metadata(index_path).unwrap();
        assert_eq!(
            (after_metadata.mtime(), after_metadata.mtime_nsec()),
            (before_metadata.mtime(), before_metadata.mtime_nsec())
        );
        assert_eq!(files(), before_files);
        assert_eq!(
            repo.git().stdout_bytes(repo.path(), &["show-ref"]).unwrap(),
            before_refs
        );
        assert_eq!(
            repo.git()
                .stdout_bytes(repo.path(), &["count-objects", "-v"])
                .unwrap(),
            before_objects
        );
    }
}

#[test]
#[cfg(unix)]
fn snapshot_grouped_untracked_directory_preserves_non_utf8_descendants() {
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;
    let repo = TestRepo::init().unwrap();
    repo.writer().commit_file("seed", "seed", "seed").unwrap();
    std::fs::create_dir(repo.path().join("untracked")).unwrap();
    let invalid = OsString::from_vec(b"untracked/bad-\xff".to_vec());
    let valid = "untracked/bad-\u{fffd}";
    std::fs::write(repo.path().join(&invalid), "invalid name content").unwrap();
    std::fs::write(repo.path().join(valid), "valid name content").unwrap();
    let before_index = std::fs::read(repo.path().join(".git/index")).unwrap();
    let scratch = tempfile::tempdir().unwrap();
    // Normal status groups this directory. Git receives its exact UTF-8 name
    // and recursively captures raw descendant names without decoding them.
    let receipt = snapshot_source(
        repo.git(),
        repo.path(),
        &WorktreeId::from_raw("grouped-paths"),
        scratch.path(),
    )
    .unwrap();
    assert_eq!(receipt.captured_paths, ["untracked/"]);
    for (path, contents) in [
        (invalid, "invalid name content"),
        (OsString::from(valid), "valid name content"),
    ] {
        let mut object = OsString::from(format!("{}:", receipt.snapshot_commit));
        object.push(path);
        assert_eq!(
            repo.git()
                .stdout_bytes(repo.path(), &[OsString::from("show"), object])
                .unwrap(),
            contents.as_bytes()
        );
    }
    assert_eq!(
        std::fs::read(repo.path().join(".git/index")).unwrap(),
        before_index
    );
}

fn add_submodule(repo: &TestRepo, inner: &TestRepo, name: &str, path: &str) {
    repo.git()
        .try_run(
            repo.path(),
            &[
                "-c",
                "protocol.file.allow=always",
                "submodule",
                "add",
                "--name",
                name,
                inner.path().to_str().unwrap(),
                path,
            ],
        )
        .unwrap();
}

#[test]
fn source_commits_observe_the_exact_gitlink_beside_a_clean_prefix() {
    let inner = TestRepo::init().unwrap();
    let original = inner.writer().commit_file("file", "old", "seed").unwrap();
    let repo = TestRepo::init().unwrap();
    let git = repo.git();
    let cwd = repo.path();
    add_submodule(&repo, &inner, "decoy", "lib");
    add_submodule(&repo, &inner, "space", "lib real");
    add_submodule(&repo, &inner, "tab", "lib\ttab");
    git.try_run(cwd, &["commit", "-qm", "record modules"])
        .unwrap();

    let scratch = tempfile::tempdir().unwrap();
    for (index, path) in ["lib real", "lib\ttab"].into_iter().enumerate() {
        let writer = repo.writer_at(cwd.join(path));
        writer.write_file("file", "new").unwrap();
        for error in source_commit_refusals(&repo) {
            assert_eq!(error, WorktreeError::DirtySubmoduleUnsupported(path.into()));
        }

        let advanced = writer.commit_file("file", "new", "advance module").unwrap();
        let id = WorktreeId::from_raw(format!("exact-gitlink-{index}"));
        let receipt = snapshot_source(git, cwd, &id, scratch.path()).unwrap();
        assert_eq!(receipt.captured_paths, [path]);
        let checkpoint = git.checkpoint_source(cwd, &[]).unwrap();
        for commit in [receipt.snapshot_commit, checkpoint] {
            for (name, expected) in [(path, &advanced), ("lib", &original)] {
                let spec = format!("{commit}:{name}");
                assert_eq!(
                    git.try_read(cwd, &["rev-parse", &spec]).unwrap().trimmed(),
                    expected.as_str()
                );
            }
        }
    }
}

fn source_commit_refusals(repo: &TestRepo) -> [WorktreeError; 2] {
    let git = repo.git();
    let cwd = repo.path();
    let scratch = tempfile::tempdir().unwrap();
    let refs = || git.stdout_bytes(cwd, &["for-each-ref"]).unwrap();
    let before = (crate::git_state(git, cwd), refs());
    let errors = [
        snapshot_source(git, cwd, &WorktreeId::from_raw("refused"), scratch.path()).unwrap_err(),
        git.checkpoint_source(cwd, &[]).unwrap_err(),
    ];
    assert_eq!((crate::git_state(git, cwd), refs()), before);
    errors
}

#[test]
fn source_commits_refuse_unmerged_gitlinks_outside_a_merge() {
    let inner = TestRepo::init().unwrap();
    inner.writer().commit_file("file", "old", "seed").unwrap();
    let repo = TestRepo::init().unwrap();
    let git = repo.git();
    let cwd = repo.path();
    let path = "lib real\ttab";
    add_submodule(&repo, &inner, "real", path);
    git.try_run(cwd, &["commit", "-qm", "record module"])
        .unwrap();
    for change in ["one", "two"] {
        repo.writer_at(cwd.join(path))
            .commit_file("file", change, change)
            .unwrap();
        repo.writer().stage(path).unwrap();
        git.try_run(cwd, &["commit", "-qm", change]).unwrap();
    }
    // A three-way read-tree installs real conflict stages without MERGE_HEAD.
    git.try_run(cwd, &["read-tree", "-m", "HEAD~2", "HEAD", "HEAD~1"])
        .unwrap();
    assert_eq!(
        git.try_read(cwd, &["ls-files", "-u", "-z"])
            .unwrap()
            .nul_fields()
            .len(),
        3
    );
    for error in source_commit_refusals(&repo) {
        assert_eq!(error, WorktreeError::DirtySubmoduleUnsupported(path.into()));
    }
}

#[test]
fn source_commits_distinguish_deinitialized_from_unmapped_gitlinks() {
    let inner = TestRepo::init().unwrap();
    inner.writer().commit_file("file", "old", "seed").unwrap();
    let repo = TestRepo::init().unwrap();
    let git = repo.git();
    let cwd = repo.path();
    let path = "lib real";
    add_submodule(&repo, &inner, "real", path);
    git.try_run(cwd, &["commit", "-qm", "record module"])
        .unwrap();
    git.try_run(cwd, &["submodule", "deinit", "--", path])
        .unwrap();
    assert!(!cwd.join(path).join(".git").exists());
    let head = repo.writer().head().unwrap();
    assert_eq!(git.checkpoint_source(cwd, &[]).unwrap(), head);
    repo.writer()
        .commit_file(".gitmodules", "", "remove mapping")
        .unwrap();
    for error in source_commit_refusals(&repo) {
        let WorktreeError::GitFailure(failure) = error else {
            panic!("expected Git's submodule failure, got {error:?}");
        };
        assert!(failure.args.iter().any(|arg| arg == "submodule"));
    }
}

#[test]
fn source_commits_refuse_non_utf8_gitlinks_without_aliasing() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    let repo = TestRepo::init().unwrap();
    let pin = repo
        .writer()
        .commit_file("bad-\u{fffd}", "decoy", "seed")
        .unwrap();
    repo.git()
        .try_run(
            repo.path(),
            &[
                OsStr::new("update-index"),
                OsStr::new("--add"),
                OsStr::new("--cacheinfo"),
                OsStr::new("160000"),
                OsStr::new(pin.as_str()),
                OsStr::from_bytes(b"bad-\xff"),
            ],
        )
        .unwrap();
    for error in source_commit_refusals(&repo) {
        assert!(
            matches!(error, WorktreeError::StorageFailure { detail, .. } if detail.contains("not valid UTF-8"))
        );
    }
}

fn local_module_manager(repo: &TestRepo, scratch: &Path) -> exomonad_worktree::WorktreeManager {
    use exomonad_worktree::{WorktreeManager, WorktreeRegistry};
    let anchor = DirectoryAnchor::open_existing(scratch).unwrap();
    WorktreeManager::new(
        GitCli::new().with_env("GIT_ALLOW_PROTOCOL", "file"),
        WorktreeRegistry::open(&anchor, "registry").unwrap(),
        scratch.join("worktrees"),
        repo.path(),
    )
}

fn assert_hidden_child_refused(repo: &TestRepo, path: &str) {
    use exomonad_worktree::WorktreeSpec;
    let scratch = tempfile::tempdir().unwrap();
    let manager = local_module_manager(repo, scratch.path());
    assert!(repo
        .git()
        .stdout_bytes(repo.path(), &["status", "--porcelain=v1", "-z"])
        .unwrap()
        .is_empty());
    let before = repository_state(repo.git(), repo.path());
    let spec = WorktreeSpec::from_current_repository("with-hidden-change");
    let error = manager.create(&spec).unwrap_err();
    assert!(
        matches!(&error, WorktreeError::SourceDirty(summary)
        if summary.unstaged == [path]),
        "{error:?}"
    );
    let expected = WorktreeError::DirtySubmoduleUnsupported(path.into());
    assert_eq!(
        manager.create(&spec.allow_dirty_snapshot()).unwrap_err(),
        expected
    );
    assert!(manager.list().unwrap().is_empty());
    for error in source_commit_refusals(repo) {
        assert_eq!(error, expected);
    }
    assert_eq!(repository_state(repo.git(), repo.path()), before);
}

#[test]
fn source_commits_distinguish_hidden_untracked_files_from_ignored_files() {
    let inner = TestRepo::init().unwrap();
    inner
        .writer()
        .commit_file(".gitignore", "build/\n", "seed")
        .unwrap();
    let repo = TestRepo::init().unwrap();
    let git = repo.git();
    let cwd = repo.path();
    let path = ".exomonad/workspace";
    add_submodule(&repo, &inner, "real", path);
    git.try_run(cwd, &["commit", "-qm", "record module"])
        .unwrap();
    git.try_run(cwd, &["config", "submodule.real.ignore", "all"])
        .unwrap();
    let child = repo.writer_at(cwd.join(path));
    git.try_run(child.cwd(), &["config", "status.showUntrackedFiles", "no"])
        .unwrap();
    child.write_file("build/cache", "ignored").unwrap();
    let base = repo.writer().head().unwrap();
    assert_eq!(git.checkpoint_source(cwd, &[]).unwrap(), base);
    child
        .write_file("Draft.hs", "module Draft where\n")
        .unwrap();
    assert_hidden_child_refused(&repo, path);

    let pin = child
        .commit_file("Draft.hs", "module Draft where\n", "advance child")
        .unwrap();
    // Once staged, the direct checkout matches the index. Only an explicit
    // comparison against HEAD can now distinguish this pin from a clean tree.
    repo.writer().stage(path).unwrap();
    let scratch = tempfile::tempdir().unwrap();
    let manager = manager_over(&repo, scratch.path());
    let spec = exomonad_worktree::WorktreeSpec::from_current_repository("advanced-pin");
    assert!(
        matches!(manager.create(&spec), Err(WorktreeError::SourceDirty(summary)) if summary.staged == [path])
    );
    let worktree = manager.create(&spec.allow_dirty_snapshot()).unwrap();
    assert!(worktree.receipt().snapshot_ref.is_some());
    assert_eq!(
        repo.writer_at(worktree.cwd().join(path)).head().unwrap(),
        pin
    );
    let checkpoint = git.checkpoint_source(cwd, &[]).unwrap();
    assert_ne!(checkpoint, base);
    assert_eq!(
        git.try_read(cwd, &["rev-parse", &format!("{checkpoint}:{path}")])
            .unwrap()
            .trimmed(),
        pin.as_str()
    );
    assert_eq!(
        std::fs::read_to_string(child.cwd().join("build/cache")).unwrap(),
        "ignored"
    );
}

#[test]
fn source_commits_check_the_child_even_when_it_hides_its_own_gitlink() {
    let nested = TestRepo::init().unwrap();
    nested
        .writer()
        .commit_file("file", "old", "nested seed")
        .unwrap();
    let inner = TestRepo::init().unwrap();
    add_submodule(&inner, &nested, "nested", "nested");
    inner
        .git()
        .try_run(inner.path(), &["commit", "-qm", "pin nested"])
        .unwrap();
    let repo = TestRepo::init().unwrap();
    let path = "child";
    add_submodule(&repo, &inner, "child", path);
    let git = repo.git();
    git.try_run(repo.path(), &["commit", "-qm", "pin child"])
        .unwrap();
    let child = repo.path().join(path);
    git.try_run(
        &child,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "update",
            "--init",
        ],
    )
    .unwrap();
    git.try_run(&child, &["config", "submodule.nested.ignore", "all"])
        .unwrap();
    let base = repo.writer().head().unwrap();
    assert_eq!(git.checkpoint_source(repo.path(), &[]).unwrap(), base);
    let nested = repo.writer_at(child.join("nested"));
    nested.write_file("file", "new").unwrap();
    assert_hidden_child_refused(&repo, path);
    nested.write_file("file", "old").unwrap();
    git.try_run(nested.cwd(), &["config", "status.showUntrackedFiles", "no"])
        .unwrap();
    nested
        .write_file("draft", "ordinary untracked file")
        .unwrap();
    assert_hidden_child_refused(&repo, path);
}

const DEP: &str = "dep with space";

struct Deinitialized {
    source: TestRepo,
    _upstream: TestRepo,
    committed: exomonad_worktree::GitOid,
    staged: exomonad_worktree::GitOid,
}

fn deinitialized_module() -> Deinitialized {
    let upstream = TestRepo::init().unwrap();
    let committed = upstream.writer().commit_file("file", "A", "first").unwrap();
    let source = TestRepo::init().unwrap();
    let git = source.git();
    let cwd = source.path();
    add_submodule(&source, &upstream, "dep", DEP);
    source
        .writer()
        .commit_file("tracked", "original", "record pin")
        .unwrap();
    let staged = upstream
        .writer()
        .commit_file("file", "B", "second")
        .unwrap();
    git.try_run(cwd, &["submodule", "deinit", "--", DEP])
        .unwrap();
    assert!(cwd.join(DEP).read_dir().unwrap().next().is_none());
    Deinitialized {
        source,
        _upstream: upstream,
        committed,
        staged,
    }
}

fn staged_deinitialized_module() -> Deinitialized {
    let fixture = deinitialized_module();
    fixture
        .source
        .git()
        .try_run(
            fixture.source.path(),
            &[
                "update-index",
                "--cacheinfo",
                "160000",
                fixture.staged.as_str(),
                DEP,
            ],
        )
        .unwrap();
    fixture
}

#[test]
fn source_commits_apply_deinitialized_removal_before_ordinary_replacements() {
    use exomonad_worktree::WorktreeSpec;
    for replacement in [false, true] {
        let fixture = deinitialized_module();
        let repo = &fixture.source;
        let (git, cwd) = (repo.git(), repo.path());
        git.try_run(cwd, &["rm", "--cached", "--", DEP]).unwrap();
        let file = format!("{DEP}/ordinary\tfile");
        if replacement {
            repo.writer().write_file(&file, "replacement").unwrap();
        }
        repo.writer().write_file("tracked", "first edit").unwrap();
        let scratch = tempfile::tempdir().unwrap();
        let manager = local_module_manager(repo, scratch.path());
        let spec = WorktreeSpec::from_current_repository("removed");
        let before = crate::checkout_state(git, cwd);
        let snapshot = manager.create(&spec.allow_dirty_snapshot()).unwrap();
        assert_eq!(crate::checkout_state(git, cwd), before);
        assert!(snapshot.receipt().snapshot_ref.is_some());
        if replacement {
            assert_eq!(
                std::fs::read_to_string(snapshot.cwd().join(&file)).unwrap(),
                "replacement"
            );
        } else {
            assert!(!snapshot.cwd().join(DEP).exists());
        }

        let excluded = git.checkpoint_source(cwd, &[DEP.into()]).unwrap();
        assert_eq!(
            git.try_read(cwd, &["rev-parse", &format!("{excluded}:{DEP}")])
                .unwrap()
                .trimmed(),
            fixture.committed.as_str()
        );
        assert!(git
            .stdout_bytes(cwd, &["ls-files", "-z", "--", DEP])
            .unwrap()
            .is_empty());
        repo.writer().write_file("tracked", "second edit").unwrap();
        let checkpoint = git.checkpoint_source(cwd, &[]).unwrap();
        assert_eq!(
            git.try_read(cwd, &["show", "HEAD:tracked"]).unwrap().stdout,
            "second edit"
        );
        if replacement {
            assert_eq!(
                git.try_read(cwd, &["show", &format!("{checkpoint}:{file}")])
                    .unwrap()
                    .stdout,
                "replacement"
            );
        } else {
            assert!(git
                .stdout_bytes(cwd, &["ls-tree", "-z", checkpoint.as_str(), "--", DEP])
                .unwrap()
                .is_empty());
        }
        assert!(git
            .stdout_bytes(cwd, &["status", "--porcelain=v1", "-z"])
            .unwrap()
            .is_empty());
    }
}

#[test]
fn managed_snapshot_preserves_staged_deinitialized_pin() {
    use exomonad_worktree::{WorktreeSource, WorktreeSpec};
    let fixture = staged_deinitialized_module();
    let repo = &fixture.source;
    let scratch = tempfile::tempdir().unwrap();
    let manager = local_module_manager(repo, scratch.path());
    repo.writer().write_file("tracked", "dirty").unwrap();
    let before = crate::checkout_state(repo.git(), repo.path());
    let committed = manager
        .create_committed_fork(&WorktreeSource::CurrentRepository)
        .unwrap();
    assert_eq!(
        repo.writer_at(committed.cwd().join(DEP)).head().unwrap(),
        fixture.committed
    );
    let spec = WorktreeSpec::from_current_repository("deinitialized");
    assert!(
        matches!(manager.create(&spec), Err(WorktreeError::SourceDirty(summary)) if summary.staged == [DEP])
    );
    let snapshot = manager.create(&spec.allow_dirty_snapshot()).unwrap();
    assert!(snapshot.receipt().snapshot_ref.is_some());
    assert_eq!(
        repo.writer_at(snapshot.cwd().join(DEP)).head().unwrap(),
        fixture.staged
    );
    assert_eq!(
        std::fs::read_to_string(snapshot.cwd().join("tracked")).unwrap(),
        "dirty"
    );
    assert_eq!(crate::checkout_state(repo.git(), repo.path()), before);
}

#[test]
fn checkpoint_preserves_deinitialized_pin_and_exclusions() {
    let fixture = staged_deinitialized_module();
    let repo = &fixture.source;
    let git = repo.git();
    let cwd = repo.path();
    let pin = |spec: &str| {
        git.try_read(cwd, &["rev-parse", &format!("{spec}:{DEP}")])
            .unwrap()
            .trimmed()
            .to_owned()
    };
    repo.writer().write_file("tracked", "first edit").unwrap();
    git.checkpoint_source(cwd, &[DEP.into()]).unwrap();
    assert_eq!(pin("HEAD"), fixture.committed.as_str());
    assert_eq!(pin(""), fixture.staged.as_str());
    repo.writer().write_file("tracked", "second edit").unwrap();
    git.checkpoint_source(cwd, &[]).unwrap();
    assert_eq!(pin("HEAD"), fixture.staged.as_str());
    assert_eq!(pin(""), fixture.staged.as_str());
    assert_eq!(
        git.try_read(cwd, &["show", "HEAD:tracked"]).unwrap().stdout,
        "second edit"
    );
}

#[test]
fn unstaged_gitlink_deletion_still_wins_over_a_staged_pin() {
    let fixture = staged_deinitialized_module();
    let repo = &fixture.source;
    let git = repo.git();
    let cwd = repo.path();
    std::fs::remove_dir(cwd.join(DEP)).unwrap();
    let scratch = tempfile::tempdir().unwrap();
    let snapshot =
        snapshot_source(git, cwd, &WorktreeId::from_raw("deleted"), scratch.path()).unwrap();
    assert_eq!(snapshot.pre_status.unstaged, [DEP]);
    let checkpoint = git.checkpoint_source(cwd, &[]).unwrap();
    for commit in [snapshot.snapshot_commit, checkpoint] {
        assert!(git
            .stdout_bytes(cwd, &["ls-tree", "-z", commit.as_str(), "--", DEP])
            .unwrap()
            .is_empty());
    }
}

#[test]
fn staged_gitlink_removal_refuses_a_retained_checkout_before_capture() {
    use exomonad_worktree::WorktreeSpec;
    let inner = TestRepo::init().unwrap();
    inner.writer().commit_file("file", "A", "first").unwrap();
    let repo = TestRepo::init().unwrap();
    let git = repo.git();
    let cwd = repo.path();
    add_submodule(&repo, &inner, "dep", DEP);
    repo.writer()
        .commit_file("tracked", "original", "pin")
        .unwrap();
    git.try_run(cwd, &["rm", "--cached", "--", DEP]).unwrap();
    let child = cwd.join(DEP);
    repo.writer_at(&child)
        .write_file("file", "uncommitted")
        .unwrap();
    repo.writer().write_file("tracked", "working edit").unwrap();

    let scratch = tempfile::tempdir().unwrap();
    let manager = manager_over(&repo, scratch.path());
    let before = repository_state(git, cwd);
    let spec = WorktreeSpec::from_current_repository("pending-removal");
    assert!(
        matches!(manager.create(&spec), Err(WorktreeError::SourceDirty(summary)) if summary.staged == [DEP])
    );
    let spec = spec.allow_dirty_snapshot();
    let expected = WorktreeError::DirtySubmoduleUnsupported(DEP.into());
    for error in source_commit_refusals(&repo) {
        assert_eq!(error, expected);
    }
    assert_eq!(manager.create(&spec).unwrap_err(), expected);
    assert!(manager.list().unwrap().is_empty());
    assert_eq!(repository_state(git, cwd), before);
    assert_eq!(
        std::fs::read_to_string(child.join("file")).unwrap(),
        "uncommitted"
    );

    // A staged deletion with no checkout left is ordinary captured work.
    std::fs::rename(child, scratch.path().join("retained")).unwrap();
    let snapshot = manager.create(&spec).unwrap();
    assert!(!snapshot.cwd().join(DEP).exists());
    let checkpoint = git.checkpoint_source(cwd, &[]).unwrap();
    assert!(git
        .stdout_bytes(cwd, &["ls-tree", "-z", checkpoint.as_str(), "--", DEP])
        .unwrap()
        .is_empty());
}

#[test]
fn managed_source_validates_edits_hidden_below_a_clean_child() {
    use exomonad_worktree::{WorktreeSource, WorktreeSpec};
    let leaf = TestRepo::init().unwrap();
    leaf.writer()
        .commit_file(".gitignore", "build/\n", "ignore generated work")
        .unwrap();
    let original = leaf
        .writer()
        .commit_file("file", "original", "seed")
        .unwrap();
    let parent_of = |inner: &TestRepo, name: &str, path: &str| {
        let parent = TestRepo::init().unwrap();
        add_submodule(&parent, inner, name, path);
        parent
            .git()
            .try_run(parent.path(), &["commit", "-qm", "pin"])
            .unwrap();
        parent
    };
    let grandchild = parent_of(&leaf, "leaf", "leaf with space");
    let child = parent_of(&grandchild, "grandchild", "grandchild");
    let direct = "vendor/child";
    let repo = parent_of(&child, "child", direct);
    let git = repo.git();
    git.try_run(
        repo.path(),
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "update",
            "--init",
            "--recursive",
        ],
    )
    .unwrap();
    let child_root = repo.path().join(direct);
    let grandchild_root = child_root.join("grandchild");
    git.try_run(
        &grandchild_root,
        &["config", "submodule.leaf.ignore", "all"],
    )
    .unwrap();
    let relative = Path::new(direct).join("grandchild/leaf with space");
    let writer = repo.writer_at(repo.path().join(&relative));
    writer.write_file("build/ignored", "generated").unwrap();
    let base = repo.writer().head().unwrap();
    assert_eq!(git.checkpoint_source(repo.path(), &[]).unwrap(), base);
    let scratch = tempfile::tempdir().unwrap();
    let manager = local_module_manager(&repo, scratch.path());
    let clean = manager
        .create(&WorktreeSpec::from_current_repository("clean"))
        .unwrap();
    assert_eq!(
        repo.writer_at(clean.cwd().join(&relative)).head().unwrap(),
        original
    );

    writer.write_file("file", "edited").unwrap();
    assert!(git
        .stdout_bytes(
            &child_root,
            &["status", "--porcelain=v1", "-z", "--ignore-submodules=none"]
        )
        .unwrap()
        .is_empty());
    assert_hidden_child_refused(&repo, direct);
    let committed = manager
        .create_committed_fork(&WorktreeSource::CurrentRepository)
        .unwrap();
    assert_eq!(
        std::fs::read_to_string(committed.cwd().join(&relative).join("file")).unwrap(),
        "original"
    );
    assert_eq!(
        std::fs::read_to_string(writer.cwd().join("file")).unwrap(),
        "edited"
    );
    writer
        .commit_file("file", "edited", "advance only the deepest checkout")
        .unwrap();
    assert_hidden_child_refused(&repo, direct);

    git.try_run(writer.cwd(), &["checkout", "--detach", original.as_str()])
        .unwrap();
    git.try_run(
        &grandchild_root,
        &["submodule", "deinit", "--", "leaf with space"],
    )
    .unwrap();
    assert_eq!(git.checkpoint_source(repo.path(), &[]).unwrap(), base);
}

#[test]
fn source_inventory_rejects_redirected_or_repeated_checkouts() {
    use exomonad_worktree::WorktreeSpec;
    let upstream = TestRepo::init().unwrap();
    upstream
        .writer()
        .commit_file("file", "old", "seed")
        .unwrap();
    let repo = TestRepo::init().unwrap();
    add_submodule(&repo, &upstream, "dep", DEP);
    let git = repo.git();
    git.try_run(repo.path(), &["commit", "-qm", "pin"]).unwrap();
    let base = repo.writer().head().unwrap();
    assert_eq!(git.checkpoint_source(repo.path(), &[]).unwrap(), base);

    let child = repo.path().join(DEP);
    let scratch = tempfile::tempdir().unwrap();
    let manager = local_module_manager(&repo, scratch.path());
    let check = || {
        let spec = WorktreeSpec::from_current_repository("alias").allow_dirty_snapshot();
        for error in [
            manager.create(&spec).unwrap_err(),
            git.checkpoint_source(repo.path(), &[]).unwrap_err(),
        ] {
            assert!(
                matches!(&error, WorktreeError::GitRepositoryIdentityMismatch {path, ..} if path == &child),
                "{error:?}"
            );
        }
        assert!(manager.list().unwrap().is_empty());
        assert_eq!(repo.writer().head().unwrap(), base);
    };
    // Corrupt the pointer to revisit the parent's own index and Git dir.
    std::fs::write(
        child.join(".git"),
        format!("gitdir: {}\n", repo.path().join(".git").display()),
    )
    .unwrap();
    check();

    // An unrelated checkout with the same commit is still not the child.
    std::fs::rename(&child, scratch.path().join("retained")).unwrap();
    std::os::unix::fs::symlink(upstream.path(), &child).unwrap();
    check();
}

#[test]
fn source_inventory_distinguishes_linked_checkouts_on_one_backing() {
    let repo = TestRepo::init().unwrap();
    let git = repo.git();
    let pin = repo
        .writer()
        .commit_file("file", "original", "seed")
        .unwrap();
    git.try_run(
        repo.path(),
        &["worktree", "add", "--detach", DEP, pin.as_str()],
    )
    .unwrap();
    add_submodule(&repo, &repo, "linked", DEP);
    git.try_run(repo.path(), &["commit", "-qm", "pin linked worktree"])
        .unwrap();
    let base = repo.writer().head().unwrap();
    assert_eq!(git.checkpoint_source(repo.path(), &[]).unwrap(), base);
    repo.writer_at(repo.path().join(DEP))
        .write_file("file", "new")
        .unwrap();
    for error in source_commit_refusals(&repo) {
        assert_eq!(error, WorktreeError::DirtySubmoduleUnsupported(DEP.into()));
    }
}
