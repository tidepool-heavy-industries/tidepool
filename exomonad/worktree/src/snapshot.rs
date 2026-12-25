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

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use crate::create::{DirtyPolicy, EXOMONAD_SNAPSHOT_REF_PREFIX};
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
    let observed = observe_source(git, source, DirtyPolicy::AllowDirtySnapshot)?;
    write_snapshot(observed, worktree_id, temp_index_dir)
}

/// Keep the clean decision and the snapshot tied to the same admitted checkouts.
pub(crate) struct ObservedSource<'a> {
    commit: SourceCommit<'a>,
    pre_status: DirtySummary,
    source_head: GitOid,
}

impl ObservedSource<'_> {
    pub(crate) fn clean_head(&self) -> Option<&GitOid> {
        self.pre_status.is_clean().then_some(&self.source_head)
    }
}

pub(crate) fn observe_source<'a>(
    git: &'a GitCli,
    source: &'a Path,
    policy: DirtyPolicy,
) -> Result<ObservedSource<'a>, WorktreeError> {
    let scope = source_write_scope(git, source)?;
    let mut pre_status = inspect::source_dirty_summary(git, source)?;
    // Child-local configuration can still hide nested changes from the parent.
    // Include the direct observations before deciding whether HEAD suffices.
    for (path, change) in &scope.changes {
        if !matches!(change, GitlinkChange::RetainedDeletion) {
            pre_status.unstaged.push(path.clone());
        }
    }
    pre_status.unstaged.sort();
    pre_status.unstaged.dedup();
    if policy == DirtyPolicy::RequireClean && !pre_status.is_clean() {
        return Err(WorktreeError::SourceDirty(pre_status));
    }
    let commit = scope.into_commit()?;
    let source_head = GitOid::from_raw(
        git.try_run(source, &["rev-parse", "HEAD"])?
            .trimmed()
            .to_string(),
    );

    Ok(ObservedSource {
        commit,
        pre_status,
        source_head,
    })
}

pub(crate) fn write_snapshot(
    observed: ObservedSource<'_>,
    worktree_id: &WorktreeId,
    temp_index_dir: &Path,
) -> Result<SnapshotReceipt, WorktreeError> {
    let ObservedSource {
        commit,
        pre_status,
        source_head,
    } = observed;
    let (git, source) = (commit.git, commit.source);
    let mut captured_paths: Vec<String> = pre_status
        .staged
        .iter()
        .cloned()
        .chain(pre_status.unstaged.iter().cloned())
        .chain(pre_status.untracked.iter().cloned())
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
    let temp_git = commit.temporary_index(temp_index_path_utf8, &[], |path| {
        captured_paths
            .binary_search_by(|entry| entry.as_str().cmp(path))
            .is_ok()
    })?;
    // The temporary index already records removed gitlinks. Only add their
    // replacements, which status reports separately as ordinary files.
    let mut additions = captured_paths
        .iter()
        .filter(|path| {
            !matches!(commit.index_only.get(*path), Some(IndexGitlink::Removed))
                || pre_status.untracked.binary_search(path).is_ok()
        })
        .peekable();
    if additions.peek().is_some() {
        let mut add_args: Vec<String> = vec![
            "--literal-pathspecs".to_string(),
            "add".to_string(),
            "--".to_string(),
        ];
        add_args.extend(additions.cloned());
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
pub(crate) struct SourceCommit<'a> {
    git: &'a GitCli,
    source: &'a Path,
    _guard: GitWriteGuard,
    index_only: BTreeMap<String, IndexGitlink>,
}

enum IndexGitlink {
    Pin(GitOid),
    Removed,
}

impl SourceCommit<'_> {
    /// Git add preserves a gitlink over an empty directory and hides ordinary
    /// files beneath it. Apply selected index-only changes first, so ordinary
    /// working-tree additions and deletions see the right kind of path.
    pub(crate) fn temporary_index(
        &self,
        index: &camino::Utf8Path,
        excluded: &[OsString],
        select_pin: impl Fn(&str) -> bool,
    ) -> Result<GitCli, WorktreeError> {
        let git = self.git.with_env("GIT_INDEX_FILE", index.as_str());
        git.try_run(self.source, &["read-tree", "HEAD"])?;
        let mut overrides = Vec::new();
        let mut removals = Vec::new();
        for (path, change) in &self.index_only {
            match change {
                IndexGitlink::Removed => {
                    removals.push(OsString::from(format!(":(top,literal){path}")))
                }
                IndexGitlink::Pin(pin) if select_pin(path) => {
                    overrides.push("--cacheinfo".to_owned());
                    overrides.push(format!("160000,{pin},{path}"));
                }
                IndexGitlink::Pin(_) => {}
            }
        }
        if !removals.is_empty() {
            let mut args: Vec<OsString> = vec![
                "rm".into(),
                "--cached".into(),
                "--ignore-unmatch".into(),
                "--".into(),
            ];
            args.extend(removals);
            args.extend(GitCli::exclusion_pathspecs(excluded));
            git.try_run(self.source, &args)?;
        }
        if !overrides.is_empty() {
            let mut args = vec!["update-index".to_owned(), "--add".to_owned()];
            args.extend(overrides);
            git.try_run(self.source, &args)?;
        }
        Ok(git)
    }
}

struct SourceWriteScope<'a> {
    commit: SourceCommit<'a>,
    changes: BTreeMap<String, GitlinkChange>,
}

enum GitlinkChange {
    ChangedPin,
    Uncommitted,
    RetainedDeletion,
}

impl<'a> SourceWriteScope<'a> {
    fn into_commit(self) -> Result<SourceCommit<'a>, WorktreeError> {
        for (path, change) in self.changes {
            if !matches!(change, GitlinkChange::ChangedPin) {
                return Err(WorktreeError::DirtySubmoduleUnsupported(path.into()));
            }
        }
        Ok(self.commit)
    }
}

pub(crate) fn checkpoint_scope<'a>(
    git: &'a GitCli,
    source: &'a Path,
) -> Result<SourceCommit<'a>, WorktreeError> {
    source_write_scope(git, source)?.into_commit()
}

#[derive(PartialEq, Eq)]
enum Submodule {
    Unmerged,
    Uninitialized(GitOid),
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
        } else if git.initialized_gitlink(source, &record.path)? {
            Submodule::Checkout { root, indexed }
        } else {
            Submodule::Uninitialized(indexed)
        };
        modules.insert(record.path, state);
    }
    Ok(modules)
}

/// The source can record a new direct pin. Every checkout below that pin
/// must already be represented by its parent's commit.
struct Checkout {
    root: PathBuf,
    via: Option<String>,
    identity: crate::git::CheckoutIdentity,
    modules: BTreeMap<String, Submodule>,
}

fn inventory(git: &GitCli, source: &Path) -> Result<Vec<Checkout>, WorktreeError> {
    let mut pending = vec![(source.to_path_buf(), None::<String>)];
    let mut checkouts = Vec::new();
    let mut seen = BTreeSet::new();
    while let Some((root, via)) = pending.pop() {
        let identity = git.checkout_identity(&root)?;
        if !seen.insert(identity.git_dir) {
            return Err(WorktreeError::GitRepositoryIdentityMismatch {
                path: root,
                detail: "source inventory revisits a checkout's Git directory".into(),
            });
        }
        let modules = submodules(git, &root)?;
        for (path, module) in &modules {
            if let Submodule::Checkout { root, .. } = module {
                pending.push((root.clone(), Some(via.as_ref().unwrap_or(path).clone())));
            }
        }
        checkouts.push(Checkout {
            root,
            via,
            identity,
            modules,
        });
    }
    Ok(checkouts)
}

/// Admit the entire backing set in one ordered transaction. Recheck the
/// recorded edges parent-first, never following a newly discovered edge
/// while holding permits for the old inventory.
fn source_write_scope<'a>(
    git: &'a GitCli,
    source: &'a Path,
) -> Result<SourceWriteScope<'a>, WorktreeError> {
    let checkouts = inventory(git, source)?;
    let paths: Vec<_> = checkouts.iter().map(|entry| entry.root.as_path()).collect();
    let guard = git.write_scope_many(&paths)?;
    if !guard.covers_checkouts(checkouts.iter().map(|c| (c.root.as_path(), c.identity))) {
        return Err(crate::storage::storage_failure(
            source,
            "source checkout identity changed while acquiring Git admission",
        ));
    }
    for checkout in &checkouts {
        if submodules(git, &checkout.root)? != checkout.modules {
            return Err(crate::storage::storage_failure(
                &checkout.root,
                "source submodule set changed while acquiring Git admission",
            ));
        }
    }
    if let Some(kind) = inspect::in_progress(git, source)? {
        return Err(WorktreeError::SourceOperationInProgress(kind));
    }
    let mut index_only = BTreeMap::new();
    let mut changes = BTreeMap::new();
    for checkout in checkouts {
        if !checkout.modules.is_empty() {
            // Validate the .gitmodules mapping without parsing display output.
            git.try_read(&checkout.root, &["submodule", "status", "--cached"])?;
        }
        if let Some(direct) = checkout.via {
            if inspect::has_uncommitted_changes(git, &checkout.root)? {
                changes.insert(direct, GitlinkChange::Uncommitted);
            }
            continue;
        }
        for (path, module) in checkout.modules {
            match module {
                Submodule::Uninitialized(indexed) => {
                    index_only.insert(path, IndexGitlink::Pin(indexed));
                }
                Submodule::Unmerged => {
                    changes.insert(path, GitlinkChange::Uncommitted);
                }
                Submodule::Checkout { root, indexed } => {
                    let head = git.try_read(&root, &["rev-parse", "--verify", "HEAD"])?;
                    if head.trimmed() != indexed.as_str() {
                        changes.insert(path, GitlinkChange::ChangedPin);
                    }
                }
            }
        }
    }
    // A retained repository is neither a staged deletion we can simply
    // commit nor an ordinary untracked directory. Git add would silently
    // reintroduce a gitlink without capturing the files inside it.
    for path in inspect::deleted_gitlinks(git, source)? {
        if git.try_exists(&source.join(&path).join(".git"))? {
            changes.insert(path, GitlinkChange::RetainedDeletion);
        } else {
            index_only.insert(path, IndexGitlink::Removed);
        }
    }
    Ok(SourceWriteScope {
        commit: SourceCommit {
            git,
            source,
            _guard: guard,
            index_only,
        },
        changes,
    })
}
