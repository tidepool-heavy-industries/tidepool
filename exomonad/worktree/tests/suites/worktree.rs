#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "integration tests assert on known-good values; .clippy.toml allows this in test code"
)]

use std::collections::BTreeMap;
use std::path::Path;
use tidepool_atomic_write::DirectoryAnchor;

use exomonad_worktree::testing::TestRepo;
use exomonad_worktree::{GitCli, WorktreeManager, WorktreeRegistry};

fn manager_over(repo: &TestRepo, base: &Path) -> WorktreeManager {
    let base_anchor = DirectoryAnchor::open_existing(base).unwrap();
    let registry = WorktreeRegistry::open(&base_anchor, "registry").expect("open registry");
    WorktreeManager::new(GitCli::new(), registry, base.join("worktrees"), repo.path())
}

// A fork can add a branch while preserving the source checkout. For a read
// or refusal, also compare the refs visible from each checkout. Linked trees
// share branches but each has its own refs/worktree namespace.
#[derive(Debug, PartialEq, Eq)]
struct GitState {
    head: String,
    branch: Option<String>,
    index: Vec<u8>,
    operation: Option<exomonad_worktree::InProgressKind>,
    staged: Vec<u8>,
    unstaged: Vec<u8>,
    status: Vec<u8>,
    reflog: Vec<u8>,
}

fn git_state(git: &GitCli, cwd: &Path) -> GitState {
    use exomonad_worktree::git::inspect;
    let read = |args: &[&str]| git.stdout_bytes(cwd, args).expect("inspect checkout");
    let admin = inspect::git_dir(git, cwd).unwrap();
    let branch = match git.read(cwd, &["symbolic-ref", "--quiet", "--short", "HEAD"]) {
        Ok(branch) => Some(branch.trimmed().to_owned()),
        Err(e) if e.exit_code == Some(1) && e.stdout.is_empty() && e.stderr.is_empty() => None,
        Err(e) => panic!("inspect branch: {e}"),
    };
    GitState {
        head: git
            .try_read(cwd, &["rev-parse", "HEAD"])
            .unwrap()
            .trimmed()
            .to_owned(),
        branch,
        index: std::fs::read(admin.join("index")).expect("read checkout index"),
        operation: inspect::in_progress(git, cwd).unwrap(),
        staged: read(&["diff", "--cached"]),
        unstaged: read(&["diff"]),
        status: read(&[
            "status",
            "--porcelain=v1",
            "-z",
            "--untracked-files=all",
            "--ignored=matching",
        ]),
        reflog: read(&["reflog", "show", "HEAD", "--format=%H %gD %gs"]),
    }
}

#[derive(Debug, PartialEq, Eq)]
struct CheckoutState {
    git: GitState,
    files: BTreeMap<String, (Vec<u8>, u32)>,
    dirty: exomonad_worktree::DirtySummary,
}

fn checkout_state(git: &GitCli, cwd: &Path) -> CheckoutState {
    CheckoutState {
        git: git_state(git, cwd),
        files: exomonad_worktree::testing::fingerprint::working_tree(cwd),
        dirty: exomonad_worktree::git::inspect::dirty_summary(git, cwd).unwrap(),
    }
}

#[derive(Debug, PartialEq, Eq)]
struct RepositoryState {
    checkout: CheckoutState,
    refs: BTreeMap<String, String>,
    branches: Vec<u8>,
}

fn repository_state(git: &GitCli, cwd: &Path) -> RepositoryState {
    let refs = git
        .stdout_bytes(cwd, &["for-each-ref", "--format=%(refname) %(objectname)"])
        .unwrap();
    RepositoryState {
        checkout: checkout_state(git, cwd),
        refs: String::from_utf8(refs)
            .expect("fixture refs are UTF-8")
            .lines()
            .map(|line| {
                let (name, oid) = line.split_once(' ').expect("ref and object ID");
                (name.to_owned(), oid.to_owned())
            })
            .collect(),
        branches: git.stdout_bytes(cwd, &["branch", "--list"]).unwrap(),
    }
}

#[path = "../binding_uncertainty.rs"]
mod binding_uncertainty;
#[path = "../dirty_snapshot.rs"]
mod dirty_snapshot;
#[path = "../durable_formats.rs"]
mod durable_formats;
#[path = "../event_monitor.rs"]
mod event_monitor;
#[path = "../journal_uncertainty.rs"]
mod journal_uncertainty;
#[path = "../merge.rs"]
mod merge;
#[path = "../mount_namespace.rs"]
mod mount_namespace;
#[path = "../retained_storage.rs"]
mod retained_storage;
#[path = "../scaffold_smoke.rs"]
mod scaffold_smoke;
#[path = "../source_build_fork.rs"]
mod source_build_fork;
#[path = "../source_checkpoint.rs"]
mod source_checkpoint;
#[path = "../storage_errors.rs"]
mod storage_errors;
#[path = "../submission_observation.rs"]
mod submission_observation;
#[path = "../workspace_membership_properties.rs"]
mod workspace_membership_properties;
#[path = "../worktree_core.rs"]
mod worktree_core;
#[path = "../worktree_head.rs"]
mod worktree_head;
