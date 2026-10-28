//! Acceptance tests for durable registry, clean worktree creation,
//! restart lookup, and the one-worktree-one-agent binding state machine.
//!
//! Every test drives a REAL temporary git repository via
//! [`exomonad_worktree::testing::TestRepo`] and [`ScriptedWriter`]. There is
//! no mock of git anywhere.

use std::collections::BTreeMap;
use std::path::Path;
use tidepool_atomic_write::DirectoryAnchor;

use exomonad_worktree::git::inspect;
use exomonad_worktree::testing::{fingerprint, TestRepo};
use exomonad_worktree::{
    AgentRef, BindingTable, BranchName, DirtySummary, GitCli, GitOid, GitRef, InProgressKind,
    WorktreeError, WorktreeId, WorktreeManager, WorktreeOrigin, WorktreeReceipt,
    WorktreeRecordStatus, WorktreeRegistry, WorktreeSource, WorktreeSpec, EXOMONAD_BRANCH_PREFIX,
};

fn manager_over(repo: &TestRepo, base: &Path) -> WorktreeManager {
    let base_anchor = DirectoryAnchor::open_existing(base).unwrap();
    let registry = WorktreeRegistry::open(&base_anchor, "registry").expect("open registry");
    WorktreeManager::new(GitCli::new(), registry, base.join("worktrees"), repo.path())
}

/// Everything a "did we dirty this repository" comparison needs: working-tree
/// bytes, the checked-out branch, `HEAD`, and the reconciled dirty summary.
struct SourceState {
    fingerprint: BTreeMap<String, (Vec<u8>, u32)>,
    branch: Option<String>,
    head: String,
    dirty: DirtySummary,
}

fn capture_state(git: &GitCli, path: &Path) -> SourceState {
    let fingerprint = fingerprint::working_tree(path);
    let branch = git
        .run(path, &["symbolic-ref", "--short", "HEAD"])
        .ok()
        .map(|o| o.trimmed().to_string());
    let head = git
        .run(path, &["rev-parse", "HEAD"])
        .expect("rev-parse HEAD")
        .trimmed()
        .to_string();
    let dirty = inspect::dirty_summary(git, path).expect("dirty_summary");
    SourceState {
        fingerprint,
        branch,
        head,
        dirty,
    }
}

fn assert_untouched(before: &SourceState, after: &SourceState) {
    assert_eq!(
        before.fingerprint, after.fingerprint,
        "working tree bytes must be unchanged"
    );
    assert_eq!(
        before.branch, after.branch,
        "checked-out branch must be unchanged"
    );
    assert_eq!(before.head, after.head, "HEAD must be unchanged");
    assert_eq!(before.dirty, after.dirty, "dirty summary must be unchanged");
}

#[test]
fn caller_labels_do_not_enter_allocated_branch_names() {
    let repo = TestRepo::init().expect("init");
    repo.writer()
        .commit_file("a.txt", "one", "first")
        .expect("commit");
    let base = tempfile::TempDir::new().expect("tempdir");
    let manager = manager_over(&repo, base.path());
    let git = GitCli::new();
    let before = capture_state(&git, repo.path());

    for label in [
        "a..b",
        "a...b",
        "a-..-b",
        "a/.b",
        "a/../b",
        "a/.../b",
        "a.lock/b",
        "a/.lock/b",
        "a.lock.lock/b",
        "a.lock",
        "a/b.lock",
        "a./b",
        "a/b",
        "a.b.c",
    ] {
        let handle = manager
            .create(&WorktreeSpec::from_current_repository(label))
            .unwrap_or_else(|error| panic!("create with label {label:?}: {error}"));
        assert_eq!(
            handle.branch().expect("created branch").as_str(),
            format!("{EXOMONAD_BRANCH_PREFIX}/{}", handle.id().as_str()),
            "{label:?}"
        );
        git.try_run(
            repo.path(),
            &[
                "check-ref-format",
                &format!(
                    "refs/heads/{}",
                    handle.branch().expect("created branch").as_str()
                ),
            ],
        )
        .expect("generated branch is a valid Git ref");
        assert_eq!(handle.receipt().status, WorktreeRecordStatus::Finalized);
        assert_eq!(
            manager
                .lookup(handle.id())
                .expect("lookup")
                .expect("registered worktree")
                .receipt(),
            handle.receipt()
        );
        assert_untouched(&before, &capture_state(&git, repo.path()));
    }
}

#[test]
fn overlong_caller_labels_do_not_change_allocated_branch_names() {
    let repo = TestRepo::init().expect("init");
    repo.writer()
        .commit_file("a.txt", "one", "first")
        .expect("commit");
    let base = tempfile::TempDir::new().expect("tempdir");
    let manager = manager_over(&repo, base.path());
    let git = GitCli::new();
    let before = capture_state(&git, repo.path());
    let long_component = format!("{}/tail", "x".repeat(300));
    let deep_path = format!("{}tail", "x/".repeat(110));

    for label in [long_component, deep_path] {
        let handle = manager
            .create(&WorktreeSpec::from_current_repository(&label))
            .unwrap_or_else(|error| panic!("create with overlong label: {error}"));
        assert_eq!(
            handle.branch().expect("created branch").as_str(),
            format!("{EXOMONAD_BRANCH_PREFIX}/{}", handle.id().as_str())
        );
        git.try_run(
            repo.path(),
            &[
                "check-ref-format",
                &format!(
                    "refs/heads/{}",
                    handle.branch().expect("created branch").as_str()
                ),
            ],
        )
        .expect("generated branch is a valid Git ref");
        assert_eq!(handle.receipt().status, WorktreeRecordStatus::Finalized);
        assert_untouched(&before, &capture_state(&git, repo.path()));
    }
}

#[test]
fn clean_creation_from_current_repository_leaves_source_untouched() {
    let repo = TestRepo::init().expect("init");
    let w = repo.writer();
    w.commit_file("a.txt", "one", "first").expect("commit");

    let base = tempfile::TempDir::new().expect("tempdir");
    let manager = manager_over(&repo, base.path());
    let git = GitCli::new();

    let before = capture_state(&git, repo.path());
    let handle = manager
        .create(&WorktreeSpec::from_current_repository("child"))
        .expect("create");
    let after = capture_state(&git, repo.path());

    assert_untouched(&before, &after);

    assert_eq!(
        handle.branch().expect("created branch").as_str(),
        format!("{EXOMONAD_BRANCH_PREFIX}/{}", handle.id().as_str())
    );
    assert_eq!(handle.source_head().as_str(), before.head);
    assert!(handle.cwd().exists());
    assert!(!handle.cwd().starts_with(repo.path()));
    assert!(handle.cwd().join("a.txt").exists());
    assert!(matches!(
        handle.receipt().origin,
        WorktreeOrigin::CurrentRepository
    ));
    assert!(handle.cwd().join(".git").is_file());
    assert_eq!(
        inspect::git_common_dir(&git, handle.cwd()).expect("resolve shared Git metadata"),
        repo.path().join(".git")
    );
}

#[test]
fn created_worktree_initializes_submodules_at_the_recorded_gitlink() {
    let workspace = TestRepo::init().expect("init workspace repository");
    workspace
        .writer()
        .commit_file("Project/Generic.hs", "module Generic where\n", "workspace")
        .expect("commit workspace module");

    let repo = TestRepo::init().expect("init project repository");
    repo.git()
        .try_run(
            repo.path(),
            &[
                "-c",
                "protocol.file.allow=always",
                "submodule",
                "add",
                workspace.path().to_str().expect("workspace path is utf8"),
                ".exomonad/workspace",
            ],
        )
        .expect("add workspace submodule");
    repo.git()
        .try_run(repo.path(), &["commit", "-q", "-m", "add workspace"])
        .expect("commit workspace gitlink");
    let recorded = repo
        .git()
        .try_run(repo.path(), &["rev-parse", "HEAD:.exomonad/workspace"])
        .expect("read recorded workspace gitlink");

    let base = tempfile::TempDir::new().expect("tempdir");
    let base_anchor = DirectoryAnchor::open_existing(base.path()).unwrap();
    // Test-only transport permission for the local fixture URL. Production
    // worktree creation does not broaden Git's protocol policy.
    let registry = WorktreeRegistry::open(&base_anchor, "registry").expect("open registry");
    let git = GitCli::new().with_env("GIT_ALLOW_PROTOCOL", "file:https:ssh:git");
    let child = WorktreeManager::new(git, registry, base.path().join("worktrees"), repo.path())
        .create(&WorktreeSpec::from_current_repository("workspace-child"))
        .expect("create child worktree");

    assert_eq!(
        GitCli::new()
            .try_run(
                &child.cwd().join(".exomonad/workspace"),
                &["rev-parse", "HEAD"]
            )
            .expect("read child workspace HEAD")
            .trimmed(),
        recorded.trimmed(),
        "the child must check out the exact gitlink recorded by its source commit"
    );
    assert!(child
        .cwd()
        .join(".exomonad/workspace/Project/Generic.hs")
        .is_file());
    let pointer = std::fs::read_to_string(child.cwd().join(".exomonad/workspace/.git"))
        .expect("read child submodule pointer");
    assert!(
        pointer.starts_with("gitdir: /"),
        "mounted child views need an absolute submodule Git pointer: {pointer}"
    );
}

#[test]
fn inherited_source_prepares_private_authored_workspace_before_mount() {
    let nested = TestRepo::init().expect("init nested repository");
    nested
        .writer()
        .commit_file("Nested.hs", "module Nested where\n", "nested module")
        .expect("commit nested module");
    let workspace = TestRepo::init().expect("init workspace repository");
    workspace
        .writer()
        .commit_file("Project/Generic.hs", "module Generic where\n", "workspace")
        .expect("commit workspace module");
    workspace
        .git()
        .try_run(
            workspace.path(),
            &[
                "-c",
                "protocol.file.allow=always",
                "submodule",
                "add",
                nested.path().to_str().expect("nested path is utf8"),
                "Modules/nested",
            ],
        )
        .expect("add nested submodule");
    workspace
        .git()
        .try_run(
            workspace.path(),
            &["commit", "-q", "-m", "record nested module"],
        )
        .expect("commit nested gitlink");
    let repo = TestRepo::init().expect("init project repository");
    repo.git()
        .try_run(
            repo.path(),
            &[
                "-c",
                "protocol.file.allow=always",
                "submodule",
                "add",
                "--name",
                "exomonad-workspace",
                workspace.path().to_str().expect("workspace path is utf8"),
                ".exomonad/workspace",
            ],
        )
        .expect("add workspace submodule");
    repo.writer()
        .commit_file(".exomonad/config.toml", "[defaults]\n", "authored config")
        .expect("commit authored config and gitlink");
    repo.writer()
        .write_file(".exomonad/config.toml", "[defaults]\nmodel = \"local\"\n")
        .expect("edit authored config");
    let committed = repo
        .git()
        .checkpoint_source(repo.path(), &[])
        .expect("checkpoint authored config");

    let storage = tempfile::TempDir::new().expect("tempdir");
    let storage_anchor = DirectoryAnchor::open_existing(storage.path()).unwrap();
    let manager = WorktreeManager::new(
        GitCli::new(),
        WorktreeRegistry::open(&storage_anchor, "registry").expect("open registry"),
        storage.path().join("worktrees"),
        repo.path(),
    );
    let prepared = manager
        .prepare_inherited_source(&WorktreeSource::CurrentRepository)
        .expect("prepare inherited child");
    let child = prepared.receipt().cwd.as_path();
    assert_eq!(prepared.receipt().source_head, committed);
    assert_eq!(
        std::fs::read_to_string(child.join(".exomonad/config.toml"))
            .expect("read child authored config"),
        "[defaults]\nmodel = \"local\"\n"
    );
    assert!(child
        .join(".exomonad/workspace/Project/Generic.hs")
        .is_file());
    assert!(
        std::fs::read_to_string(child.join(".exomonad/workspace/.git"))
            .expect("read child submodule pointer")
            .starts_with("gitdir: /")
    );
    assert!(
        std::fs::read_to_string(child.join(".exomonad/workspace/Modules/nested/.git"))
            .expect("read nested submodule pointer")
            .starts_with("gitdir: /")
    );
    assert!(
        !child.join("README.md").exists(),
        "ordinary files await the mounted view"
    );
    assert_eq!(
        std::fs::read_to_string(repo.path().join(".exomonad/config.toml"))
            .expect("read parent config"),
        "[defaults]\nmodel = \"local\"\n"
    );
}

#[test]
fn created_worktree_fetches_an_unpublished_workspace_commit_from_its_parent() {
    let upstream_workspace = TestRepo::init().expect("init upstream workspace");
    upstream_workspace
        .writer()
        .commit_file(
            "Project/Generic.hs",
            "module Generic where\n",
            "published workspace",
        )
        .expect("commit published workspace module");

    let repo = TestRepo::init().expect("init project repository");
    repo.git()
        .try_run(
            repo.path(),
            &[
                "-c",
                "protocol.file.allow=always",
                "submodule",
                "add",
                "--name",
                "exomonad-workspace",
                upstream_workspace
                    .path()
                    .to_str()
                    .expect("workspace path is utf8"),
                ".exomonad/workspace",
            ],
        )
        .expect("add workspace submodule");
    let parent_workspace = repo.path().join(".exomonad/workspace");
    repo.git()
        .try_run(&parent_workspace, &["checkout", "-q", "-b", "local-only"])
        .expect("create unpublished workspace branch");
    let unpublished = repo
        .writer_at(&parent_workspace)
        .commit_file(
            "Project/Private.hs",
            "module Private where\n",
            "unpublished workspace change",
        )
        .expect("commit unpublished workspace change");
    repo.git()
        .try_run(repo.path(), &["add", "--", ".exomonad/workspace"])
        .expect("stage unpublished gitlink");
    repo.git()
        .try_run(
            repo.path(),
            &["commit", "-q", "-m", "record local workspace commit"],
        )
        .expect("commit project gitlink");
    let upstream_url = repo
        .git()
        .try_run(
            repo.path(),
            &[
                "config",
                "--file",
                ".gitmodules",
                "--get",
                "submodule.exomonad-workspace.url",
            ],
        )
        .expect("read upstream URL");

    let base = tempfile::TempDir::new().expect("tempdir");
    let base_anchor = DirectoryAnchor::open_existing(base.path()).unwrap();
    let registry = WorktreeRegistry::open(&base_anchor, "registry").expect("open registry");
    // Parent-local transport must work with ordinary production Git policy;
    // the child cannot fetch this commit from the upstream URL.
    let git = GitCli::new();
    let manager = WorktreeManager::new(git, registry, base.path().join("worktrees"), repo.path());
    let parent = manager
        .create(&WorktreeSpec::from_current_repository(
            "local-workspace-parent",
        ))
        .expect("create parent from local workspace commit");
    let child = manager
        .create(&WorktreeSpec::from_worktree(
            parent.id().clone(),
            "local-workspace-child",
        ))
        .expect("create child from parent's local workspace repository");

    let child_workspace = child.cwd().join(".exomonad/workspace");
    assert_eq!(
        GitCli::new()
            .try_run(&child_workspace, &["rev-parse", "HEAD"])
            .expect("read child workspace HEAD")
            .trimmed(),
        unpublished.as_str(),
        "child should receive the parent-local commit absent from the upstream repo"
    );
    assert!(child_workspace.join("Project/Private.hs").is_file());
    assert_eq!(
        GitCli::new()
            .try_run(
                child.cwd(),
                &[
                    "config",
                    "--file",
                    ".gitmodules",
                    "--get",
                    "submodule.exomonad-workspace.url",
                ],
            )
            .expect("read child's recorded upstream URL")
            .trimmed(),
        upstream_url.trimmed(),
        "the command-scoped URL override must not rewrite .gitmodules"
    );
    assert_eq!(
        GitCli::new()
            .try_run(
                child.cwd(),
                &[
                    "config",
                    "--local",
                    "--get",
                    "submodule.exomonad-workspace.url",
                ],
            )
            .expect("read child's initialized upstream URL")
            .trimmed(),
        upstream_url.trimmed(),
        "initialization must persist the upstream URL, not the command override"
    );
    assert_eq!(
        GitCli::new()
            .try_run(&child_workspace, &["remote", "get-url", "origin"])
            .expect("read child's workspace clone origin")
            .trimmed(),
        upstream_url.trimmed(),
        "the local bootstrap transport must not persist as the clone origin"
    );
}

#[test]
fn source_checkout_registration_is_idempotent_and_non_mutating() {
    let repo = TestRepo::init().expect("init");
    repo.writer()
        .commit_file("base.txt", "base", "base")
        .expect("commit base");
    let base = tempfile::TempDir::new().expect("tempdir");
    let manager = manager_over(&repo, base.path());
    let git = GitCli::new();
    let before = capture_state(&git, repo.path());

    let first = manager
        .register_source_checkout()
        .expect("register clean source");
    let second = manager
        .register_source_checkout()
        .expect("repeat registration");

    assert_eq!(first.id(), second.id());
    assert_eq!(first.cwd(), repo.path());
    assert_eq!(first.receipt().origin, WorktreeOrigin::SourceCheckout);
    assert_eq!(
        first.branch().map(|branch| branch.as_str()),
        before.branch.as_deref()
    );
    assert_untouched(&before, &capture_state(&git, repo.path()));
}

#[test]
fn source_checkout_registration_adopts_dirty_detached_checkout_by_identity() {
    let repo = TestRepo::init().expect("init");
    repo.writer()
        .commit_file("base.txt", "base", "base")
        .expect("commit base");
    let writer = repo.writer();
    writer
        .write_file("base.txt", "staged")
        .expect("stage content");
    writer.stage("base.txt").expect("stage file");
    writer
        .write_file("base.txt", "staged and unstaged")
        .expect("modify file");
    writer
        .write_file("untracked.txt", "mine")
        .expect("write user file");
    repo.git()
        .try_run(repo.path(), &["checkout", "--detach", "-q"])
        .expect("detach source checkout");
    let base = tempfile::TempDir::new().expect("tempdir");
    let manager = manager_over(&repo, base.path());
    let git = GitCli::new();
    let before = capture_state(&git, repo.path());

    let first = manager
        .register_source_checkout()
        .expect("adopt dirty detached source");
    let after_first = capture_state(&git, repo.path());
    assert_untouched(&before, &after_first);
    assert_eq!(first.cwd(), repo.path());
    assert_eq!(first.branch(), None);
    assert_eq!(first.receipt().source_head.as_str(), before.head);

    // Registration identifies this checkout path. A later source change does
    // not create a second identity or rewrite the originally recorded receipt.
    repo.writer()
        .write_file("later.txt", "later")
        .expect("change source after adoption");
    let before_second = capture_state(&git, repo.path());
    let second = manager
        .register_source_checkout()
        .expect("repeat adoption after source changes");
    assert_untouched(&before_second, &capture_state(&git, repo.path()));
    assert_eq!(first.id(), second.id());
    assert_eq!(second.receipt(), first.receipt());
    assert_eq!(
        std::fs::read_to_string(repo.path().join("base.txt")).expect("read staged file"),
        "staged and unstaged"
    );
    assert_eq!(
        std::fs::read_to_string(repo.path().join("untracked.txt")).unwrap(),
        "mine"
    );
}

#[test]
fn source_checkout_adoption_reuses_an_existing_managed_path_identity() {
    let repo = TestRepo::init().expect("init");
    repo.writer()
        .commit_file("base.txt", "base", "base")
        .expect("commit base");
    let base = tempfile::TempDir::new().expect("registry root");
    let original = manager_over(&repo, base.path());
    let managed = original
        .create(&WorktreeSpec::from_current_repository("source"))
        .expect("create managed checkout");
    let count_before = original.list().unwrap().len();

    // A second manager views that same path as its configured source root,
    // with a separate allocation directory but the shared durable registry.
    let adopted_manager = WorktreeManager::new(
        GitCli::new(),
        original.registry().clone(),
        base.path().join("alternate-worktrees"),
        managed.cwd(),
    );
    let adopted = adopted_manager
        .register_source_checkout()
        .expect("adopt already registered managed checkout");
    assert_eq!(adopted.id(), managed.id());
    assert_eq!(adopted.receipt(), managed.receipt());
    assert_eq!(original.list().unwrap().len(), count_before);
}

#[test]
fn equal_labels_do_not_alias_worktree_allocations() {
    let repo = TestRepo::init().expect("init");
    repo.writer()
        .commit_file("base.txt", "base", "base")
        .expect("commit base");
    let base = tempfile::TempDir::new().expect("tempdir");
    let manager = manager_over(&repo, base.path());

    let parent = manager
        .create(&WorktreeSpec::from_current_repository("worker"))
        .expect("create first worktree");
    let child = manager
        .create(&WorktreeSpec::from_worktree(parent.id().clone(), "worker"))
        .expect("create second worktree with same label");
    assert_ne!(parent.id(), child.id());
    assert_ne!(parent.branch(), child.branch());
    for handle in [&parent, &child] {
        let branch = handle.branch().expect("managed worktree branch");
        GitCli::new()
            .try_run(
                repo.path(),
                &[
                    "check-ref-format",
                    &format!("refs/heads/{}", branch.as_str()),
                ],
            )
            .expect("allocated branch is valid");
        assert_eq!(
            manager.lookup(handle.id()).unwrap().unwrap().id(),
            handle.id()
        );
    }
}

#[test]
fn worker_commit_is_visible_in_shared_namespace_without_moving_source_head() {
    let repo = TestRepo::init().expect("init");
    repo.writer()
        .commit_file("base.txt", "base", "base")
        .expect("commit base");
    let source_head = repo.writer().head().expect("source head");

    let base = tempfile::TempDir::new().expect("tempdir");
    let manager = manager_over(&repo, base.path());
    let handle = manager
        .create(&WorktreeSpec::from_current_repository("shared-git"))
        .expect("create");
    let worker = repo.writer_at(handle.cwd());
    worker
        .commit_file("candidate.txt", "candidate", "candidate")
        .expect("commit candidate");
    let candidate = worker.head().expect("candidate head");
    let git = GitCli::new();
    git.try_run(handle.cwd(), &["config", "tidepool.worker", "yes"])
        .expect("write shared config");

    assert_eq!(
        repo.writer().head().expect("source head after work"),
        source_head
    );
    let source_worker_ref = format!(
        "refs/heads/{}",
        handle.branch().expect("created branch").as_str()
    );
    assert_eq!(
        git.run(
            repo.path(),
            &["show-ref", "--hash", "--verify", &source_worker_ref]
        )
        .expect("worker branch visible at source")
        .trimmed(),
        candidate.as_str()
    );
    assert_eq!(
        git.run(repo.path(), &["config", "--get", "tidepool.worker"])
            .expect("shared config visible")
            .trimmed(),
        "yes"
    );
    assert!(git
        .run(
            repo.path(),
            &[
                "cat-file",
                "-e",
                &format!("{}^{{commit}}", candidate.as_str())
            ]
        )
        .is_ok());
    assert!(!repo.path().join("candidate.txt").exists());
}

#[test]
fn clean_creation_from_a_ref() {
    let repo = TestRepo::init().expect("init");
    let w = repo.writer();
    w.commit_file("a.txt", "one", "first").expect("commit");
    let tagged = w.head().expect("head");
    repo.git()
        .try_run(repo.path(), &["tag", "v1"])
        .expect("tag");
    w.commit_file("b.txt", "two", "second").expect("commit");

    let base = tempfile::TempDir::new().expect("tempdir");
    let manager = manager_over(&repo, base.path());

    let handle = manager
        .create(&WorktreeSpec::from_ref(GitRef::from_raw("v1"), "from-ref"))
        .expect("create");

    assert_eq!(handle.source_head().as_str(), tagged.as_str());
    assert!(handle.cwd().join("a.txt").exists());
    assert!(!handle.cwd().join("b.txt").exists());
    assert!(matches!(
        &handle.receipt().origin,
        WorktreeOrigin::Ref(r) if r.as_str() == "v1"
    ));
}

#[test]
fn clean_creation_from_another_managed_worktree() {
    let repo = TestRepo::init().expect("init");
    let w = repo.writer();
    w.commit_file("a.txt", "one", "first").expect("commit");

    let base = tempfile::TempDir::new().expect("tempdir");
    let manager = manager_over(&repo, base.path());
    let git = GitCli::new();

    let parent = manager
        .create(&WorktreeSpec::from_current_repository("parent"))
        .expect("create parent");
    let parent_writer = repo.writer_at(parent.cwd());
    parent_writer
        .commit_file("p.txt", "parent-only", "parent commit")
        .expect("commit in parent worktree");

    let before = capture_state(&git, parent.cwd());
    let child = manager
        .create(&WorktreeSpec::from_worktree(parent.id().clone(), "child"))
        .expect("create from worktree");
    let after = capture_state(&git, parent.cwd());

    assert_untouched(&before, &after);

    assert_eq!(child.source_head().as_str(), before.head);
    assert!(child.cwd().join("p.txt").exists());
    match &child.receipt().origin {
        WorktreeOrigin::Worktree(id) => assert_eq!(id, parent.id()),
        other => panic!("expected Worktree origin, got {other:?}"),
    }
}

/// The durable receipt records the immediate checkout a child was seeded
/// from, even though every linked worktree shares one Git namespace.
#[test]
fn from_worktree_creation_records_each_immediate_seed_repository() {
    let repo = TestRepo::init().expect("init");
    repo.writer()
        .commit_file("a.txt", "one", "first")
        .expect("commit");

    let base = tempfile::TempDir::new().expect("tempdir");
    let manager = manager_over(&repo, base.path());

    let a = manager
        .create(&WorktreeSpec::from_current_repository("a"))
        .expect("create a");
    assert_eq!(a.receipt().source_repository, repo.path());

    let b = manager
        .create(&WorktreeSpec::from_worktree(a.id().clone(), "b"))
        .expect("create b from a");
    assert_eq!(b.receipt().source_repository, a.cwd());

    // Chained: c is seeded from b's current state.
    let c = manager
        .create(&WorktreeSpec::from_worktree(b.id().clone(), "c"))
        .expect("create c from b");
    assert_eq!(c.receipt().source_repository, b.cwd());
}

#[test]
fn dirty_source_refuses_by_default() {
    let repo = TestRepo::init().expect("init");
    let w = repo.writer();
    w.commit_file("a.txt", "one", "first").expect("commit");
    w.write_file("a.txt", "dirty")
        .expect("dirty the working tree");

    let base = tempfile::TempDir::new().expect("tempdir");
    let manager = manager_over(&repo, base.path());

    let err = manager
        .create(&WorktreeSpec::from_current_repository("child"))
        .expect_err("dirty source must refuse");
    match err {
        WorktreeError::SourceDirty(summary) => {
            assert_eq!(summary.unstaged, vec!["a.txt".to_string()]);
            assert!(summary.staged.is_empty());
            assert!(summary.untracked.is_empty());
        }
        other => panic!("expected SourceDirty, got {other:?}"),
    }

    // Refused before any registry row or worktree materializes.
    assert!(manager.list().expect("list").is_empty());
}

#[test]
fn source_mid_rebase_refuses() {
    let repo = TestRepo::init().expect("init");
    let w = repo.writer();
    w.commit_file("x.txt", "base\n", "base")
        .expect("base commit");
    w.checkout_new_branch("feature").expect("branch");
    w.commit_file("x.txt", "feature change\n", "feature commit")
        .expect("feature commit");
    w.checkout("main").expect("checkout main");
    w.commit_file("x.txt", "main change\n", "main commit")
        .expect("main commit");
    w.checkout("feature").expect("checkout feature");
    assert!(
        w.rebase_onto("main").is_err(),
        "expected a conflicting rebase to stop mid-way"
    );

    let base = tempfile::TempDir::new().expect("tempdir");
    let manager = manager_over(&repo, base.path());

    let err = manager
        .create(&WorktreeSpec::from_current_repository("child"))
        .expect_err("mid-rebase source must refuse");
    assert!(
        matches!(
            err,
            WorktreeError::SourceOperationInProgress(InProgressKind::Rebase)
        ),
        "expected SourceOperationInProgress(Rebase), got {err:?}"
    );
}

#[test]
fn registry_and_lookup_survive_a_fresh_manager_over_the_same_root() {
    let repo = TestRepo::init().expect("init");
    repo.writer()
        .commit_file("a.txt", "one", "first")
        .expect("commit");

    let base = tempfile::TempDir::new().expect("tempdir");
    let id = {
        let manager = manager_over(&repo, base.path());
        let handle = manager
            .create(&WorktreeSpec::from_current_repository("child"))
            .expect("create");
        handle.id().clone()
    };

    // A second, independent manager/registry over the same on-disk root — as
    // a fresh process restarting would build.
    let fresh = manager_over(&repo, base.path());
    let found = fresh
        .lookup(&id)
        .expect("lookup")
        .expect("still registered after restart");
    assert_eq!(found.id(), &id);
    assert!(found.cwd().exists());

    let listed = fresh.list().expect("list");
    assert!(listed
        .iter()
        .any(|s| s.receipt.worktree_id == id && s.present));
}

#[test]
fn hand_deleted_worktree_is_lost_not_recreated() {
    let repo = TestRepo::init().expect("init");
    repo.writer()
        .commit_file("a.txt", "one", "first")
        .expect("commit");

    let base = tempfile::TempDir::new().expect("tempdir");
    let manager = manager_over(&repo, base.path());
    let handle = manager
        .create(&WorktreeSpec::from_current_repository("child"))
        .expect("create");
    let id = handle.id().clone();
    let cwd = handle.cwd().to_path_buf();

    std::fs::remove_dir_all(&cwd).expect("remove worktree dir by hand");

    let err = manager.lookup(&id).expect_err("lost worktree must error");
    assert!(matches!(&err, WorktreeError::WorktreeLost(lost) if lost == &id));

    // Second lookup: still lost, never silently recreated.
    let err2 = manager.lookup(&id).expect_err("still lost");
    assert!(matches!(err2, WorktreeError::WorktreeLost(_)));
    assert!(
        !cwd.exists(),
        "a lost worktree must never be recreated on disk"
    );

    let listed = manager.list().expect("list");
    let summary = listed
        .iter()
        .find(|s| s.receipt.worktree_id == id)
        .expect("still listed after loss");
    assert!(!summary.present);
}

/// The crash window `create` exists to make discoverable: a `Provisional` row
/// written before `git worktree add` runs, with no matching directory on disk
/// (as if the process died in between the two registry writes). Retain-first
/// means this row is never quietly dropped or auto-finalized — this pins what
/// `list`/`lookup` actually do with it today, not any new recovery behavior.
#[test]
fn provisional_row_with_no_directory_is_visible_not_recreated() {
    let repo = TestRepo::init().expect("init");
    repo.writer()
        .commit_file("a.txt", "one", "first")
        .expect("commit");

    let base = tempfile::TempDir::new().expect("tempdir");
    let manager = manager_over(&repo, base.path());

    let id = manager.registry().mint_id().expect("mint id");
    let cwd = base.path().join("worktrees").join(id.as_str());
    let receipt = WorktreeReceipt {
        worktree_id: id.clone(),
        cwd: cwd.clone(),
        branch: Some(BranchName::from_raw(format!(
            "exomonad/worktree/provisional-{}",
            id.as_str()
        ))),
        source_head: GitOid::from_raw("f".repeat(40)),
        snapshot_ref: None,
        origin: WorktreeOrigin::CurrentRepository,
        source_repository: repo.path().to_path_buf(),
        created_at_ms: 0,
        status: WorktreeRecordStatus::Provisional,
    };
    manager
        .registry()
        .put(&receipt)
        .expect("put provisional row");
    assert!(
        !cwd.exists(),
        "the crash window: no directory was ever materialized"
    );

    // list(): the row is simply visible, with its recorded status intact —
    // retain-first means it stays, it is not hidden or auto-finalized.
    let listed = manager.list().expect("list");
    let summary = listed
        .iter()
        .find(|s| s.receipt.worktree_id == id)
        .expect("provisional row is listed like any other");
    assert!(!summary.present, "no directory backs it");
    assert_eq!(summary.receipt.status, WorktreeRecordStatus::Provisional);

    // Missing storage remains lost, even for a provisional row. Present but
    // provisional storage is separately refused as unfinished initialization.
    let err = manager
        .lookup(&id)
        .expect_err("no directory backs this row");
    assert!(matches!(&err, WorktreeError::WorktreeLost(lost) if lost == &id));
}

/// An unknown id and a LOST id are different failures and must stay
/// distinguishable. Collapsing them would tell an operator investigating a
/// vanished worktree that it never existed — hiding data loss behind a typo.
#[test]
fn an_unregistered_id_is_not_reported_as_a_lost_worktree() {
    let repo = TestRepo::init().expect("init");
    repo.writer()
        .commit_file("a.txt", "one", "first")
        .expect("commit");
    let base = tempfile::TempDir::new().expect("registry base");
    let manager = manager_over(&repo, base.path());

    // Never registered anywhere: lookup says "no such record", and seeding a
    // worktree from it names it as unregistered rather than lost.
    let unknown = WorktreeId::from_raw("wt-never-existed");
    assert!(
        manager
            .lookup(&unknown)
            .expect("lookup is not an error")
            .is_none(),
        "an unregistered id is Ok(None), not an error"
    );

    let err = manager
        .create(&WorktreeSpec::from_worktree(unknown.clone(), "child"))
        .expect_err("seeding from an unregistered id must fail");
    assert!(
        matches!(&err, WorktreeError::WorktreeNotRegistered(id) if id == &unknown),
        "expected WorktreeNotRegistered, got {err:?}"
    );

    // Registered then removed by hand: the OTHER failure, still reported as loss.
    let handle = manager
        .create(&WorktreeSpec::from_current_repository("real"))
        .expect("create");
    let lost_id = handle.id().clone();
    std::fs::remove_dir_all(handle.cwd()).expect("remove worktree dir by hand");

    let lost = manager
        .lookup(&lost_id)
        .expect_err("lost worktree must error");
    assert!(
        matches!(&lost, WorktreeError::WorktreeLost(id) if id == &lost_id),
        "a removed worktree is lost, not unregistered: {lost:?}"
    );
}

#[test]
fn list_never_fails_when_one_of_several_worktrees_is_lost() {
    let repo = TestRepo::init().expect("init");
    repo.writer()
        .commit_file("a.txt", "one", "first")
        .expect("commit");

    let base = tempfile::TempDir::new().expect("tempdir");
    let manager = manager_over(&repo, base.path());
    let survivor = manager
        .create(&WorktreeSpec::from_current_repository("survivor"))
        .expect("create survivor");
    let victim = manager
        .create(&WorktreeSpec::from_current_repository("victim"))
        .expect("create victim");

    std::fs::remove_dir_all(victim.cwd()).expect("remove victim by hand");

    let listed = manager.list().expect("list must not fail on a lost entry");
    let survivor_row = listed
        .iter()
        .find(|s| s.receipt.worktree_id == *survivor.id())
        .expect("survivor listed");
    let victim_row = listed
        .iter()
        .find(|s| s.receipt.worktree_id == *victim.id())
        .expect("victim listed");
    assert!(survivor_row.present);
    assert!(!victim_row.present);
}

#[test]
fn dirty_summary_classifies_staged_unstaged_untracked_and_counts_ignored() {
    let repo = TestRepo::init().expect("init");
    let w = repo.writer();
    w.commit_file("tracked.txt", "one", "first")
        .expect("commit");
    w.write_file("tracked.txt", "changed").expect("write");
    w.write_file("staged.txt", "new").expect("write");
    w.stage("staged.txt").expect("stage");
    w.write_file("untracked.txt", "new").expect("write");
    w.write_file(".gitignore", "ignored.txt\n").expect("write");
    w.stage(".gitignore").expect("stage");
    w.write_file("ignored.txt", "ignored").expect("write");

    let git = GitCli::new();
    let summary = inspect::dirty_summary(&git, repo.path()).expect("dirty_summary");

    assert_eq!(summary.unstaged, vec!["tracked.txt".to_string()]);
    assert_eq!(
        summary.staged,
        vec![".gitignore".to_string(), "staged.txt".to_string()]
    );
    assert_eq!(summary.untracked, vec!["untracked.txt".to_string()]);
    assert_eq!(summary.ignored_excluded, 1);
    assert!(!summary.is_clean());

    let summary_again = inspect::dirty_summary(&git, repo.path()).expect("dirty_summary again");
    assert_eq!(
        summary, summary_again,
        "two reads of the same state must compare equal"
    );
}

#[test]
fn dirty_summary_is_empty_and_sorted_on_a_clean_repository() {
    let repo = TestRepo::init().expect("init");
    let w = repo.writer();
    w.commit_file("z.txt", "one", "first").expect("commit");
    w.commit_file("a.txt", "two", "second").expect("commit");

    let git = GitCli::new();
    let summary = inspect::dirty_summary(&git, repo.path()).expect("dirty_summary");
    assert!(summary.is_clean());
    assert_eq!(summary.ignored_excluded, 0);
}

#[test]
fn binding_allows_exact_actor_peers_but_one_active_workspace_per_actor() {
    let base = tempfile::TempDir::new().expect("tempdir");
    let base_anchor = DirectoryAnchor::open_existing(base.path()).unwrap();
    let mut table = BindingTable::open(&base_anchor, "bindings").expect("open bindings");

    let worktree = WorktreeId::from_raw("wt-test");
    let agent_a = AgentRef::from_raw("agent-a");
    let agent_b = AgentRef::from_raw("agent-b");
    assert!(exomonad_worktree::WorkspaceAccess::ReadWrite
        .permits(exomonad_worktree::WorkspaceAccess::ReadOnly));
    assert!(exomonad_worktree::WorkspaceAccess::ReadWrite
        .permits(exomonad_worktree::WorkspaceAccess::ReadWrite));
    assert!(exomonad_worktree::WorkspaceAccess::ReadOnly
        .permits(exomonad_worktree::WorkspaceAccess::ReadOnly));
    assert!(!exomonad_worktree::WorkspaceAccess::ReadOnly
        .permits(exomonad_worktree::WorkspaceAccess::ReadWrite));

    let lease_a = table
        .bind(
            &worktree,
            &agent_a,
            exomonad_worktree::WorkspaceAccess::ReadWrite,
            1000,
        )
        .expect("first bind succeeds");
    let lease_b = table
        .bind(
            &worktree,
            &agent_b,
            exomonad_worktree::WorkspaceAccess::ReadOnly,
            2000,
        )
        .expect("a peer may attach to the same worktree");
    assert_eq!(
        table.membership(&worktree, &agent_a).unwrap().access(),
        exomonad_worktree::WorkspaceAccess::ReadWrite
    );
    assert_eq!(
        table.membership(&worktree, &agent_b).unwrap().access(),
        exomonad_worktree::WorkspaceAccess::ReadOnly
    );
    assert_eq!(table.participants(&worktree).unwrap().count(), 2);
    assert_eq!(table.active_for_agent(&agent_a), Some(&worktree));
    assert_eq!(table.active_for_agent(&agent_b), Some(&worktree));

    let other = WorktreeId::from_raw("wt-other");
    assert!(matches!(
        table.bind(
            &other,
            &agent_a,
            exomonad_worktree::WorkspaceAccess::ReadOnly,
            3000
        ),
        Err(WorktreeError::WorktreeAuthorityDenied(_))
    ));

    lease_a.complete(&mut table).expect("settle one peer");
    assert!(table.membership(&worktree, &agent_a).is_none());
    assert!(table.membership(&worktree, &agent_b).is_some());
    assert_eq!(table.participants(&worktree).unwrap().count(), 1);
    drop(lease_b);

    // Reopen retains diagnostic participants but issues no process-local
    // authority until recovery confirms the exact actor attachment.
    drop(table);
    let mut fresh = BindingTable::open(&base_anchor, "bindings").expect("reopen bindings");
    assert!(fresh.membership(&worktree, &agent_b).is_none());
    assert!(fresh.active_for_agent(&agent_b).is_none());
    assert_eq!(fresh.participants(&worktree).unwrap().count(), 1);
    let recovered = fresh
        .recover_active(&worktree, &agent_b, &agent_b, 4000)
        .expect("recover confirmed peer attachment");
    assert_eq!(
        fresh.membership(&worktree, &agent_b).unwrap().access(),
        exomonad_worktree::WorkspaceAccess::ReadOnly
    );
    assert_eq!(fresh.active_for_agent(&agent_b), Some(&worktree));
    recovered
        .release(&mut fresh)
        .expect("release recovered membership");
}

#[test]
fn settling_a_released_binding_also_permits_rebind() {
    let base = tempfile::TempDir::new().expect("tempdir");
    let base_anchor = DirectoryAnchor::open_existing(base.path()).unwrap();
    let mut table = BindingTable::open(&base_anchor, "bindings").expect("open bindings");

    let worktree = WorktreeId::from_raw("wt-release-test");
    let agent_a = AgentRef::from_raw("agent-a");
    let agent_b = AgentRef::from_raw("agent-b");

    let lease = table
        .bind(
            &worktree,
            &agent_a,
            exomonad_worktree::WorkspaceAccess::ReadWrite,
            1000,
        )
        .expect("bind");
    let peer = table
        .bind(
            &worktree,
            &agent_b,
            exomonad_worktree::WorkspaceAccess::ReadOnly,
            1001,
        )
        .expect("peer bind");
    lease.release(&mut table).expect("release");
    assert!(table.membership(&worktree, &agent_a).is_none());
    assert_eq!(
        table.membership(&worktree, &agent_b).unwrap().access(),
        exomonad_worktree::WorkspaceAccess::ReadOnly
    );
    assert_eq!(table.participants(&worktree).unwrap().count(), 1);
    peer.complete(&mut table).expect("complete peer");
}

/// The never-dirty-the-source invariant, caught at the one moment it can still
/// be prevented. Typed rather than a panic so a resident can catch it and fall
/// back to a correct root instead of dying on a misconfiguration.
#[test]
fn registry_open_refuses_a_root_inside_a_working_tree() {
    let repo = TestRepo::init().expect("init");
    repo.writer()
        .commit_file("seed.txt", "seed\n", "seed source")
        .expect("seed source repository");
    let repo_anchor = DirectoryAnchor::open_existing(repo.path()).unwrap();
    let nested = repo.path().join("nested-registry");
    let git = GitCli::new();
    let before = capture_state(&git, repo.path());

    match WorktreeRegistry::open(&repo_anchor, "nested-registry") {
        Err(WorktreeError::InvalidRegistryRoot { root, inside }) => {
            assert!(
                root.ends_with("nested-registry"),
                "the refusal names the offending root, not some ancestor: {}",
                root.display()
            );
            assert!(
                nested.starts_with(&inside),
                "the refusal names the working tree it is inside: {}",
                inside.display()
            );
        }
        other => panic!("expected InvalidRegistryRoot, got {other:?}"),
    }
    assert!(!nested.exists(), "rejection must not create source files");
    assert_untouched(&before, &capture_state(&git, repo.path()));
}

#[cfg(unix)]
#[test]
fn registry_open_rejects_nested_and_symlink_roots_before_creating_them() {
    let repo = TestRepo::init().expect("init");
    let repo_anchor = DirectoryAnchor::open_existing(repo.path()).unwrap();
    repo.writer()
        .commit_file("seed.txt", "seed\n", "seed source")
        .expect("seed source repository");
    let nested_target = repo.path().join("nested-target");
    std::fs::create_dir(&nested_target).expect("nested target");
    let alias = repo.path().join("alias");
    std::os::unix::fs::symlink(&nested_target, &alias).expect("symlink");
    let git = GitCli::new();
    let before = capture_state(&git, repo.path());
    for relative in ["absent/deep/registry", "alias/registry"] {
        let path = repo.path().join(relative);
        assert!(matches!(
            WorktreeRegistry::open(&repo_anchor, relative),
            Err(WorktreeError::InvalidRegistryRoot { .. })
        ));
        assert!(!path.exists());
    }
    assert_untouched(&before, &capture_state(&git, repo.path()));
}

#[cfg(unix)]
#[test]
fn registry_open_rejects_parent_traversal_and_allows_missing_external_root() {
    let repo = TestRepo::init().expect("init");
    let repo_anchor = DirectoryAnchor::open_existing(repo.path()).unwrap();
    let nested_target = repo.path().join("nested-target");
    std::fs::create_dir(&nested_target).expect("nested target");
    let alias = repo.path().join("alias");
    std::os::unix::fs::symlink(&nested_target, &alias).expect("symlink");
    assert!(matches!(
        WorktreeRegistry::open(&repo_anchor, "alias/../rejected-registry"),
        Err(WorktreeError::StorageFailure { .. })
    ));
    assert!(!repo.path().join("rejected-registry").exists());

    let external = tempfile::TempDir::new().expect("external root");
    let external_anchor = DirectoryAnchor::open_existing(external.path()).unwrap();
    let outside = external.path().join("new/deep/registry");
    let registry = WorktreeRegistry::open(&external_anchor, "new/deep/registry")
        .expect("missing external root is valid");
    assert_eq!(
        registry.root(),
        outside.canonicalize().expect("canonical root")
    );
}

#[test]
fn inherited_git_config_environment_is_scrubbed_in_child_process() {
    const CHILD: &str = "TIDEPOOL_GIT_CONFIG_ENV_CHILD";
    if std::env::var_os(CHILD).is_some() {
        let repo = TestRepo::init().expect("init child repo");
        repo.git()
            .try_run(repo.path(), &["config", "core.bare", "false"])
            .expect("set local core.bare");
        let value = GitCli::new()
            .try_run(repo.path(), &["config", "--bool", "core.bare"])
            .expect("query default core.bare");
        assert_eq!(value.trimmed(), "false");
        let explicit = GitCli::new()
            .with_env("GIT_CONFIG_COUNT", "1")
            .with_env("GIT_CONFIG_KEY_0", "core.bare")
            .with_env("GIT_CONFIG_VALUE_0", "true")
            .try_run(repo.path(), &["config", "--bool", "core.bare"])
            .expect("query explicit override");
        assert_eq!(explicit.trimmed(), "true");
        return;
    }
    let config = tempfile::NamedTempFile::new().expect("config file");
    std::fs::write(config.path(), "[core]\n\tbare = true\n").expect("write config");
    let exe = std::env::current_exe().expect("test executable");
    #[allow(clippy::disallowed_methods, reason = "isolated child test process")]
    let output = std::process::Command::new(exe)
        .args([
            "--exact",
            "inherited_git_config_environment_is_scrubbed_in_child_process",
            "--nocapture",
        ])
        .env(CHILD, "1")
        .env("GIT_CONFIG_COUNT", "1")
        .env("GIT_CONFIG_KEY_0", "core.bare")
        .env("GIT_CONFIG_VALUE_0", "true")
        .env("GIT_CONFIG_PARAMETERS", "'core.bare=true'")
        .env("GIT_CONFIG_GLOBAL", config.path())
        .output()
        .expect("run isolated test child");
    assert!(
        output.status.success(),
        "child test failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// A git failure that is NOT "no repository here" — a corrupt `.git` — must
/// REFUSE the nesting check, not silently read it as "safe, nothing to nest
/// inside". Fail-open here would let the never-dirty-the-source invariant
/// skip itself on any git malfunction, not just a genuine absence of a
/// repository.
#[test]
fn registry_open_refuses_a_root_it_cannot_even_check_for_nesting() {
    let base = tempfile::TempDir::new().expect("tempdir");
    let base_anchor = DirectoryAnchor::open_existing(base.path()).unwrap();
    let root = base.path().join("corrupt-git-root");
    std::fs::create_dir_all(&root).expect("mkdir");
    // A `.git` that exists but is not a valid gitfile pointer or repository
    // directory — `git rev-parse` fails with "invalid gitfile format", not
    // with "not a git repository", so this must NOT be read as "clean, no
    // nesting" the way a genuine non-repository is.
    std::fs::write(root.join(".git"), "not a real gitfile pointer\n").expect("write garbage .git");

    match WorktreeRegistry::open(&base_anchor, "corrupt-git-root") {
        Err(WorktreeError::GitFailure(receipt)) => {
            assert!(
                receipt.cwd.ends_with("corrupt-git-root"),
                "the refusal names the offending path: {}",
                receipt.cwd.display()
            );
        }
        other => panic!("expected GitFailure naming the corrupt path, got {other:?}"),
    }
}

#[test]
fn git_directory_probes_preserve_repository_absence_and_corruption() {
    let repo = TestRepo::init().expect("init repository");
    let git = repo.git();
    let git_directory = repo.path().join(".git");
    assert_eq!(inspect::git_dir(git, repo.path()).unwrap(), git_directory);
    assert_eq!(
        inspect::git_common_dir(git, repo.path()).unwrap(),
        git_directory
    );
    assert_eq!(inspect::in_progress(git, repo.path()).unwrap(), None);

    let absent = tempfile::TempDir::new().expect("non-repository directory");
    for probe in [inspect::git_dir, inspect::git_common_dir] {
        assert_eq!(
            probe(git, absent.path()),
            Err(WorktreeError::NotARepository(absent.path().to_path_buf()))
        );
    }

    let corrupt = tempfile::TempDir::new().expect("corrupt repository directory");
    std::fs::write(corrupt.path().join(".git"), "invalid gitfile\n")
        .expect("write corrupt gitfile");
    for probe in [
        inspect::git_dir as fn(&GitCli, &Path) -> Result<_, _>,
        inspect::git_common_dir,
    ] {
        match probe(git, corrupt.path()) {
            Err(WorktreeError::GitFailure(receipt)) => {
                assert_eq!(receipt.cwd, corrupt.path());
                // Git admission resolves the common directory first, so the
                // receipt names that failing command for either probe.
                assert_eq!(
                    receipt.args,
                    ["rev-parse", "--path-format=absolute", "--git-common-dir"]
                );
                assert_eq!(receipt.exit_code, Some(128));
                assert!(
                    receipt.stderr.contains("invalid gitfile format"),
                    "{receipt:?}"
                );
            }
            other => panic!("expected retained Git failure, got {other:?}"),
        }
    }
    assert!(matches!(
        inspect::in_progress(git, corrupt.path()),
        Err(WorktreeError::GitFailure(_))
    ));
}

/// The binding table enforces isolation from IN-MEMORY rows, so exactly one
/// live table may own a root — a second owner could see "unbound" and bind
/// the same worktree to a second agent. A second `open` (same process or, via
/// the same flock, another process) must refuse loudly; releasing the first
/// owner frees the root.
#[test]
fn binding_table_refuses_a_second_live_owner_over_one_root() {
    use exomonad_worktree::BindingTable;
    let base = tempfile::TempDir::new().expect("tempdir");
    let base_anchor = DirectoryAnchor::open_existing(base.path()).unwrap();

    let first = BindingTable::open(&base_anchor, "bindings").expect("first owner opens");
    let second = BindingTable::open(&base_anchor, "bindings");
    assert!(
        matches!(second, Err(WorktreeError::StorageFailure { .. })),
        "a second live owner must be refused, got {second:?}"
    );

    drop(first);
    BindingTable::open(&base_anchor, "bindings").expect("the root is free once the owner drops");
}

#[test]
fn binding_owner_probe_leaves_an_absent_root_absent() {
    let base = tempfile::TempDir::new().unwrap();
    let root = base.path().join("bindings");

    assert!(!BindingTable::has_live_owner(&root).unwrap());
    assert!(
        !root.exists(),
        "the probe must not create storage or a lock file"
    );
}

#[test]
fn binding_owner_probe_observes_lifetime_lock_and_release() {
    let base = tempfile::TempDir::new().unwrap();
    let base_anchor = DirectoryAnchor::open_existing(base.path()).unwrap();
    let root = base.path().join("bindings");
    let owner = BindingTable::open(&base_anchor, "bindings").unwrap();

    assert!(BindingTable::has_live_owner(&root).unwrap());
    drop(owner);
    assert!(!BindingTable::has_live_owner(&root).unwrap());
}

#[test]
fn binding_owner_probe_does_not_read_or_reconcile_binding_rows() {
    let base = tempfile::TempDir::new().unwrap();
    let root = base.path().join("bindings");
    std::fs::create_dir(&root).unwrap();
    let lock_path = root.join(".owner.lock");
    let binding_path = root.join("retained.json");
    let original = b"unread binding bytes\n";
    std::fs::write(&lock_path, b"lock bytes\n").unwrap();
    std::fs::write(&binding_path, original).unwrap();

    assert!(!BindingTable::has_live_owner(&root).unwrap());
    assert_eq!(std::fs::read(&binding_path).unwrap(), original);
    assert_eq!(std::fs::read(&lock_path).unwrap(), b"lock bytes\n");
}

#[test]
fn binding_owner_probe_fails_closed_on_unreadable_lock_path() {
    let base = tempfile::TempDir::new().unwrap();
    let root = base.path().join("bindings");
    std::fs::create_dir(&root).unwrap();
    std::fs::create_dir(root.join(".owner.lock")).unwrap();

    assert!(matches!(
        BindingTable::has_live_owner(&root),
        Err(WorktreeError::StorageFailure { .. })
    ));
}

#[test]
fn binding_table_waits_for_release_without_stealing_live_ownership() {
    use exomonad_worktree::BindingTable;
    use std::time::Duration;
    let base = tempfile::TempDir::new().unwrap();
    let base_anchor = DirectoryAnchor::open_existing(base.path()).unwrap();

    let first = BindingTable::open(&base_anchor, "bindings").unwrap();
    assert!(
        BindingTable::open_with_timeout(&base_anchor, "bindings", Duration::from_millis(20))
            .is_err()
    );
    let release = std::thread::spawn(move || {
        #[allow(clippy::disallowed_methods, reason = "sync test thread, not async")]
        std::thread::sleep(Duration::from_millis(50));
        drop(first);
    });
    let second =
        BindingTable::open_with_timeout(&base_anchor, "bindings", Duration::from_secs(2)).unwrap();
    release.join().unwrap();
    assert!(BindingTable::open(&base_anchor, "bindings").is_err());
    drop(second);
    BindingTable::open(&base_anchor, "bindings").unwrap();
}

#[test]
fn dirty_summary_one_pass_matches_two_query_status_with_directory_grouping() {
    use exomonad_worktree::git::parse_porcelain_v1_z;
    use std::collections::BTreeSet;
    let repo = TestRepo::init().unwrap();
    let w = repo.writer();
    w.commit_file(".gitignore", "ignored-dir/\n*.ignored\n", "ignore")
        .unwrap();
    w.commit_file("rename-source", "rename\n", "rename seed")
        .unwrap();
    let original = "original\n".repeat(100);
    w.commit_file("copy-source", &original, "copy seed")
        .unwrap();
    repo.git()
        .try_run(repo.path(), &["config", "status.renames", "copies"])
        .unwrap();
    let odd_destination = "renamed\n\t雪\\\"";
    repo.git()
        .try_run(repo.path(), &["mv", "rename-source", odd_destination])
        .unwrap();
    w.write_file("copied", &original).unwrap();
    w.write_file(
        "copy-source",
        &format!("changed\n{}", "original\n".repeat(99)),
    )
    .unwrap();
    w.stage("copied").unwrap();
    w.stage("copy-source").unwrap();
    w.write_file("copy-source", "unstaged change").unwrap();
    for path in [
        "ignored-dir/a",
        "ignored-dir/b",
        "root.ignored",
        "untracked-dir/file",
        "untracked-dir/child.ignored",
        "mixed/child.ignored",
        "-[literal]\n雪",
    ] {
        w.write_file(path, "bytes").unwrap();
    }
    let git = repo.git();
    let ordinary = git
        .stdout_bytes(
            repo.path(),
            &["status", "--porcelain=v1", "-z", "--untracked-files=normal"],
        )
        .unwrap();
    let ignored = git
        .stdout_bytes(
            repo.path(),
            &[
                "status",
                "--porcelain=v1",
                "-z",
                "--untracked-files=normal",
                "--ignored=matching",
            ],
        )
        .unwrap();
    let ordinary = parse_porcelain_v1_z(&ordinary).unwrap();
    assert!(ordinary
        .iter()
        .any(|e| e.x == 'C' && e.orig_path == Some("copy-source")));
    assert!(ordinary
        .iter()
        .any(|e| e.x == 'R' && e.path == odd_destination));
    let mut expected = exomonad_worktree::DirtySummary::default();
    let mut staged = BTreeSet::new();
    let mut unstaged = BTreeSet::new();
    for e in ordinary {
        if (e.x, e.y) == ('?', '?') {
            expected.untracked.push(e.path.to_owned());
        } else {
            if e.x != ' ' {
                staged.insert(e.path.to_owned());
                staged.extend(e.orig_path.map(str::to_owned));
            }
            if e.y != ' ' {
                unstaged.insert(e.path.to_owned());
                unstaged.extend(e.orig_path.map(str::to_owned));
            }
        }
    }
    expected.staged = staged.into_iter().collect();
    expected.unstaged = unstaged.into_iter().collect();
    expected.untracked.sort();
    expected.ignored_excluded = parse_porcelain_v1_z(&ignored)
        .unwrap()
        .iter()
        .filter(|e| (e.x, e.y) == ('!', '!'))
        .count();
    assert_eq!(expected.ignored_excluded, 4);
    assert!(expected.untracked.contains(&"untracked-dir/".to_owned()));
    assert_eq!(inspect::dirty_summary(git, repo.path()).unwrap(), expected);
}
