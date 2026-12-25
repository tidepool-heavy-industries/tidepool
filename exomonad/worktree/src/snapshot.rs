//! Dirty-source snapshots.
//!
//! `allowDirtySnapshot` gives a child the source's exact current content
//! without the operator having committed anything. It writes a hidden synthetic
//! commit through a TEMPORARY git index and parks it on a Tidepool-owned ref.
//!
//! ## The untouched-source proof
//!
//! This is the whole lane. The source repository must be byte-identical before
//! and after, across every one of:
//!
//! 1. the checked-out branch and `HEAD`;
//! 2. the ordinary index (`.git/index`) — content AND mtime-sensitive staging
//!    state, so a `git status` right after is not slower or different;
//! 3. staged content (what `git diff --cached` reports);
//! 4. unstaged content (what `git diff` reports);
//! 5. working-tree file bytes, including mode bits;
//! 6. untracked files (still untracked, still present, unmodified);
//! 7. ignored files (still ignored, still present, NOT captured);
//! 8. reflogs and the branch namespace (no new branch, no `HEAD` reflog entry).
//!
//! The mechanism: `GIT_INDEX_FILE` pointed at a temp path, `git read-tree HEAD`
//! into it, `git add` the selected paths into it, `git write-tree` from it,
//! `git commit-tree` with the source `HEAD` as parent, `git update-ref` the
//! Tidepool snapshot ref. Every one of those invocations carries the temp index
//! in its environment ([`crate::git::GitCli::with_env`]); the source index is
//! never opened for write. The temp index lives outside the source tree.
//!
//! ## What is captured
//!
//! Tracked staged content, tracked unstaged content, and non-ignored untracked
//! files. Ignored files are excluded — a build directory is not part of the
//! program, and copying one into every child worktree is how a snapshot becomes
//! a disk-space incident.
//!
//! ## What is refused, loudly
//!
//! A dirty submodule ([`WorktreeError::DirtySubmoduleUnsupported`]) and any
//! in-progress merge/rebase/cherry-pick
//! ([`WorktreeError::SourceOperationInProgress`]). A synthetic commit of a
//! half-merged tree is a reproducible base for the wrong program, so refusing
//! is the correct outcome, not a limitation to work around.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::create::EXOMONAD_SNAPSHOT_REF_PREFIX;
use crate::error::{DirtySummary, WorktreeError};
use crate::git::{inspect, GitCli, GitWriteGuard, IndexEntry, IndexQuery, IndexStage};
use crate::id::{GitOid, GitRef, WorktreeId};

/// What a snapshot captured, recorded alongside the worktree receipt.
///
/// `pre_status` is the source's dirty state as observed BEFORE the snapshot.
/// It is kept because the synthetic commit deliberately does not claim the
/// operator made a commit, and the only honest account of what the base
/// represents is what the tree actually looked like at the time.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SnapshotReceipt {
    pub snapshot_ref: GitRef,
    pub snapshot_commit: GitOid,
    pub source_head: GitOid,
    /// Repository-relative paths included in the synthetic commit, sorted.
    pub captured_paths: Vec<String>,
    pub pre_status: DirtySummary,
}

/// Write the synthetic snapshot commit. Does not create a worktree; returns the
/// base a managed branch is then rooted at.
pub fn snapshot_source(
    git: &GitCli,
    source: &Path,
    worktree_id: &WorktreeId,
    temp_index_dir: &Path,
) -> Result<SnapshotReceipt, WorktreeError> {
    let scope = source_write_scope(git, source)?;
    let pre_status = inspect::dirty_summary(git, source)?;
    let source_head = GitOid::from_raw(
        git.try_run(source, &["rev-parse", "HEAD"])?
            .trimmed()
            .to_string(),
    );

    let mut captured_paths: Vec<String> = pre_status
        .staged
        .iter()
        .cloned()
        .chain(pre_status.unstaged.iter().cloned())
        .chain(pre_status.untracked.iter().cloned())
        .chain(scope.changed_gitlinks)
        .collect();
    captured_paths.sort();
    captured_paths.dedup();

    // Callers hand this dir in as a path, not a promise — the manager-owned
    // path (`<worktree_root>/.tidepool-snapshot-index/<id>`) does not exist on
    // a fresh root, and git creates the index FILE but never its parent dirs.
    std::fs::create_dir_all(temp_index_dir).map_err(|e| WorktreeError::StorageFailure {
        path: temp_index_dir.to_path_buf(),
        detail: e.to_string(),
    })?;
    let temp_index_path = temp_index_dir.join(format!("{}.index", worktree_id.as_str()));
    // `GIT_INDEX_FILE` routes git's own read/write to this path — a lossy
    // mangle here would silently point git at the wrong file. Decode once,
    // typed, rather than handing git text that doesn't name the file we just
    // created.
    let temp_index_path_utf8 = camino::Utf8Path::from_path(&temp_index_path).ok_or_else(|| {
        WorktreeError::StorageFailure {
            path: temp_index_path.clone(),
            detail: "temp index path is not valid UTF-8".to_string(),
        }
    })?;
    let temp_git = git.with_env("GIT_INDEX_FILE", temp_index_path_utf8.as_str());

    temp_git.try_run(source, &["read-tree", "HEAD"])?;
    if !captured_paths.is_empty() {
        let mut add_args: Vec<String> = vec![
            "--literal-pathspecs".to_string(),
            "add".to_string(),
            "--".to_string(),
        ];
        add_args.extend(captured_paths.iter().cloned());
        temp_git.try_run(source, &add_args)?;
    }
    let tree = temp_git
        .try_run(source, &["write-tree"])?
        .trimmed()
        .to_string();
    // best-effort: the temp index lives in a scratch location; a leftover
    // file here doesn't affect correctness, only tidiness.
    std::fs::remove_file(&temp_index_path).ok();

    let message = format!(
        "tidepool: dirty-source snapshot for worktree {worktree_id}\n\nSource HEAD: {source_head}\n{pre_status}"
    );
    let snapshot_commit = GitOid::from_raw(
        git.try_run(
            source,
            &[
                "commit-tree",
                &tree,
                "-p",
                source_head.as_str(),
                "-m",
                &message,
            ],
        )?
        .trimmed()
        .to_string(),
    );

    let snapshot_ref = GitRef::from_raw(format!("{EXOMONAD_SNAPSHOT_REF_PREFIX}/{worktree_id}"));
    git.try_run(
        source,
        &[
            "update-ref",
            snapshot_ref.as_str(),
            snapshot_commit.as_str(),
        ],
    )?;

    Ok(SnapshotReceipt {
        snapshot_ref,
        snapshot_commit,
        source_head,
        captured_paths,
        pre_status,
    })
}

/// The guard keeps the exact observed source and its checked-out submodules
/// admitted until the caller has committed the working tree.
pub(crate) struct SourceWriteScope {
    _guard: GitWriteGuard,
    changed_gitlinks: Vec<String>,
}

#[derive(PartialEq, Eq)]
enum Submodule {
    Unmerged,
    Uninitialized,
    Checkout { root: PathBuf, indexed: GitOid },
}

fn submodules(git: &GitCli, source: &Path) -> Result<BTreeMap<String, Submodule>, WorktreeError> {
    let mut modules = BTreeMap::new();
    for record in IndexQuery::Gitlinks.read(git, source)? {
        let IndexEntry::Gitlink(indexed) = record.entry else {
            continue;
        };
        let root = source.join(&record.path);
        let state = if record.stage != IndexStage::Merged {
            Submodule::Unmerged
        } else if git.try_exists(&root.join(".git"))? {
            Submodule::Checkout { root, indexed }
        } else {
            Submodule::Uninitialized
        };
        modules.insert(record.path, state);
    }
    Ok(modules)
}

/// Discover the backing set before admission, then verify it under the sorted
/// permits. The same inventory drives the dirtiness check and gitlink capture.
pub(crate) fn source_write_scope(
    git: &GitCli,
    source: &Path,
) -> Result<SourceWriteScope, WorktreeError> {
    let modules = submodules(git, source)?;
    let mut paths = vec![source];
    paths.extend(modules.values().filter_map(|module| match module {
        Submodule::Checkout { root, .. } => Some(root.as_path()),
        _ => None,
    }));
    let guard = git.write_scope_many(&paths)?;
    if submodules(git, source)? != modules {
        return Err(crate::storage::storage_failure(
            source,
            "source submodule set changed while acquiring Git admission",
        ));
    }
    if let Some(kind) = inspect::in_progress(git, source)? {
        return Err(WorktreeError::SourceOperationInProgress(kind));
    }
    if !modules.is_empty() {
        // Keep Git's validation of the .gitmodules mapping. Its human-readable
        // output is never a path source.
        git.try_read(source, &["submodule", "status", "--cached"])?;
    }
    let mut changed_gitlinks = Vec::new();
    for (path, module) in modules {
        let (root, indexed) = match module {
            Submodule::Uninitialized => continue,
            Submodule::Unmerged => {
                return Err(WorktreeError::DirtySubmoduleUnsupported(path.into()))
            }
            Submodule::Checkout { root, indexed } => (root, indexed),
        };
        // A superproject commit records only a nested HEAD. Reject uncommitted
        // data before any mutation, but capture a clean checkout's new pin.
        if !git
            .stdout_bytes(&root, &["status", "--porcelain=v1", "-z"])?
            .is_empty()
        {
            return Err(WorktreeError::DirtySubmoduleUnsupported(path.into()));
        }
        let head = git.try_read(&root, &["rev-parse", "--verify", "HEAD"])?;
        if head.trimmed() != indexed.as_str() {
            changed_gitlinks.push(path);
        }
    }
    Ok(SourceWriteScope {
        _guard: guard,
        changed_gitlinks,
    })
}
