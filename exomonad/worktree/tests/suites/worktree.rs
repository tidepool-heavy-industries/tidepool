#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "integration tests assert on known-good values; .clippy.toml allows this in test code"
)]

use std::path::Path;
use tidepool_atomic_write::DirectoryAnchor;

use exomonad_worktree::testing::TestRepo;
use exomonad_worktree::{GitCli, WorktreeManager, WorktreeRegistry};

fn manager_over(repo: &TestRepo, base: &Path) -> WorktreeManager {
    let base_anchor = DirectoryAnchor::open_existing(base).unwrap();
    let registry = WorktreeRegistry::open(&base_anchor, "registry").expect("open registry");
    WorktreeManager::new(GitCli::new(), registry, base.join("worktrees"), repo.path())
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
