//! Merge one exact child commit into an integration worktree through `GitCli`.
//!
//! [`try_merge`] distinguishes conflicts from invocation failures. It aborts
//! a conflicted merge before returning [`MergeOutcome::ManualGitRequired`];
//! other git failures remain [`WorktreeError::GitFailure`]. A merge that lands
//! but cannot synchronize its workspace checkout also requires manual Git
//! work and names the landed commit. Conflict resolution stays with the caller.

use std::collections::BTreeMap;
use std::path::Path;

use crate::error::{InProgressKind, WorktreeError};
use crate::git::{inspect, GitCli};
use crate::id::{BranchName, GitOid};

const WORKSPACE_PATH: &str = ".exomonad/workspace";

/// The result of merging one exact commit into a target worktree. A `git`
/// invocation failure that is NOT this — an unknown branch, a locked index,
/// anything that never entered a merge at all — is `Err(WorktreeError::
/// GitFailure(_))` instead; this type only ever describes a merge that
/// actually started.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MergeOutcome {
    AlreadyContained {
        source: GitOid,
        target: GitOid,
    },
    FastForwarded {
        source: GitOid,
        before: GitOid,
        after: GitOid,
    },
    CreatedMergeCommit {
        source: GitOid,
        before: GitOid,
        commit: GitOid,
    },
    /// The conservative operation could not finish automatically. A conflicted
    /// merge was aborted, so `target` is both the starting and final HEAD.
    /// If the merge landed but workspace synchronization or branch advance
    /// failed, `target` is the landed result. `reason` distinguishes the cases.
    ManualGitRequired {
        source: GitOid,
        target: GitOid,
        reason: String,
        paths: Vec<String>,
    },
}

/// Merge `source` into the worktree at `target_cwd`. A direct descendant
/// fast-forwards; divergent histories use one explicit merge commit.
/// `source_cwd` is the explicitly registered checkout that supplied `source`,
/// not a path inferred from a branch name. If both checkouts have initialized
/// `.exomonad/workspace`, a missing source gitlink commit is fetched from that
/// source workspace repository before Git performs the superproject merge.
///
/// A failed merge with a live `MERGE_HEAD` must be aborted even when its
/// conflict paths cannot be read. Only unmerged index entries establish
/// a conflict. A failing pre-merge-commit hook can also leave `MERGE_HEAD`
/// behind and should return the original Git failure after restoration.
///
/// `advance` names a branch to move to the merge result once the merge lands —
/// the integration branch a fold publishes to, which is not the branch checked
/// out in `target_cwd`. Its value is read BEFORE the merge and passed to
/// `git update-ref` as the expected old value, so a branch that moved
/// meanwhile fails the compare-and-swap instead of losing the commit that
/// moved it; that refusal, and any other `update-ref` failure, is reported as
/// `ManualGitRequired` over a merge that did happen. The same applies when
/// synchronizing an initialized workspace checkout fails after the merge.
pub fn try_merge(
    git: &GitCli,
    target_cwd: &Path,
    source_cwd: &Path,
    source: &GitOid,
    source_branch: Option<&BranchName>,
    advance: Option<&BranchName>,
    message: &str,
) -> Result<MergeOutcome, WorktreeError> {
    let target_workspace = target_cwd.join(WORKSPACE_PATH);
    let source_workspace = source_cwd.join(WORKSPACE_PATH);
    let mut scoped = vec![target_cwd];
    let target_initialized = git.try_exists(&target_workspace.join(".git"))?;
    let source_initialized = git.try_exists(&source_workspace.join(".git"))?;
    if target_initialized {
        scoped.push(target_workspace.as_path());
    }
    if source_initialized {
        scoped.push(source_workspace.as_path());
    }
    let _write = git.write_scope_many(&scoped)?;
    if git.try_exists(&target_workspace.join(".git"))? != target_initialized
        || git.try_exists(&source_workspace.join(".git"))? != source_initialized
    {
        return Err(crate::storage::storage_failure(
            target_cwd,
            "workspace repository set changed while acquiring Git admission",
        ));
    }
    if let Some(kind) = inspect::in_progress(git, target_cwd)? {
        return Err(WorktreeError::SourceOperationInProgress(kind));
    }
    let dirty = inspect::dirty_summary(git, target_cwd)?;
    if !dirty.is_clean() {
        return Err(WorktreeError::SourceDirty(dirty));
    }
    let target = GitOid::from_raw(git.try_run(target_cwd, &["rev-parse", "HEAD"])?.trimmed());

    git.try_run(
        target_cwd,
        &["cat-file", "-e", &format!("{}^{{commit}}", source.as_str())],
    )?;
    if let Some(branch) = source_branch {
        let observed = GitOid::from_raw(
            git.try_run(target_cwd, &["rev-parse", branch.as_str()])?
                .trimmed(),
        );
        if &observed != source {
            return Ok(MergeOutcome::ManualGitRequired {
                source: source.clone(),
                target,
                reason: format!(
                    "source branch `{}` moved to {}; expected {}",
                    branch.as_str(),
                    observed.as_str(),
                    source.as_str()
                ),
                paths: Vec::new(),
            });
        }
    }

    // Read before any mutation: this is the expected old value the advance is
    // pinned to, and an advance branch that does not resolve at all is an
    // ordinary git failure over a repository nothing has touched yet.
    let advance_from = advance
        .map(|branch| read_branch(git, target_cwd, branch))
        .transpose()?;
    let advancing = advance.zip(advance_from.as_ref());

    if is_ancestor(git, target_cwd, source, &target)? {
        return Ok(MergeOutcome::AlreadyContained {
            source: source.clone(),
            target,
        });
    }
    fetch_missing_workspace_gitlink(git, target_cwd, source_cwd, source)?;
    if is_ancestor(git, target_cwd, &target, source)? {
        git.try_run(target_cwd, &["merge", "--ff-only", source.as_str()])?;
        let after = head(git, target_cwd)?;
        if let Err(error) = update_initialized_workspace(git, target_cwd, &after) {
            return Ok(workspace_sync_handoff(source, after, error));
        }
        if let Err(reason) = advance_branch(git, target_cwd, advancing, &after) {
            return Ok(MergeOutcome::ManualGitRequired {
                source: source.clone(),
                target: after,
                reason,
                paths: Vec::new(),
            });
        }
        return Ok(MergeOutcome::FastForwarded {
            source: source.clone(),
            before: target,
            after,
        });
    }

    let receipt = match git.run(
        target_cwd,
        &["merge", "--no-ff", "-m", message, source.as_str()],
    ) {
        Ok(_) => {
            let commit = head(git, target_cwd)?;
            if let Err(error) = update_initialized_workspace(git, target_cwd, &commit) {
                return Ok(workspace_sync_handoff(source, commit, error));
            }
            if let Err(reason) = advance_branch(git, target_cwd, advancing, &commit) {
                return Ok(MergeOutcome::ManualGitRequired {
                    source: source.clone(),
                    target: commit,
                    reason,
                    paths: Vec::new(),
                });
            }
            return Ok(MergeOutcome::CreatedMergeCommit {
                source: source.clone(),
                before: target,
                commit,
            });
        }
        Err(receipt) => receipt,
    };

    if inspect::in_progress(git, target_cwd)? != Some(InProgressKind::Merge) {
        return Err(WorktreeError::GitFailure(receipt));
    }

    // The index supplies both the paths and competing gitlink commits.
    // Abort destroys that evidence. Defer even a failed read until restoration.
    let unmerged = git.nul_records(target_cwd, &["ls-files", "-u", "-z"]);
    git.try_run(target_cwd, &["merge", "--abort"])?;
    if head(git, target_cwd)? != target || inspect::in_progress(git, target_cwd)?.is_some() {
        return Err(WorktreeError::GitFailure(receipt));
    }

    let records = unmerged?;
    if records.is_empty() {
        return Err(WorktreeError::GitFailure(receipt));
    }
    let entries = unmerged_entries(&records).ok_or_else(|| {
        crate::storage::storage_failure(target_cwd, "malformed unmerged index record")
    })?;
    let reason = match gitlink_conflict_report(&entries) {
        Some(report) => format!(
            "merge conflict contains only gitlinks; merge the workspace commits inside the workspace and bump the gitlink once ({report}); target was restored to its starting state"
        ),
        None => "merge conflict; target was restored to its starting state".into(),
    };

    Ok(MergeOutcome::ManualGitRequired {
        source: source.clone(),
        target,
        reason,
        paths: entries.into_keys().map(str::to_owned).collect(),
    })
}

/// Make a source commit's workspace gitlink object available to the target
/// workspace repository when both checkouts have initialized
/// `.exomonad/workspace`. This transfers objects only; it never checks out,
/// merges, or changes either nested worktree. Missing/uninitialized workspace
/// checkouts keep ordinary Git's existing behavior.
fn fetch_missing_workspace_gitlink(
    git: &GitCli,
    target_cwd: &Path,
    source_cwd: &Path,
    source: &GitOid,
) -> Result<(), WorktreeError> {
    let Some(workspace_commit) = tree_gitlink_oid(git, target_cwd, source, WORKSPACE_PATH)? else {
        return Ok(());
    };
    let target_workspace = target_cwd.join(WORKSPACE_PATH);
    let source_workspace = source_cwd.join(WORKSPACE_PATH);
    if !git.try_exists(&target_workspace.join(".git"))?
        || !git.try_exists(&source_workspace.join(".git"))?
    {
        return Ok(());
    }

    let object = format!("{workspace_commit}^{{commit}}");
    if git
        .try_run(&target_workspace, &["cat-file", "-e", &object])
        .is_ok()
    {
        return Ok(());
    }

    let Some(source_workspace) = source_workspace.to_str() else {
        return Ok(());
    };
    git.try_run(
        &target_workspace,
        &["fetch", "--no-tags", source_workspace, &workspace_commit],
    )?;
    Ok(())
}

/// Keep an already initialized checkout aligned with the gitlink that landed.
/// Git refuses this checkout if it would overwrite local workspace changes.
fn update_initialized_workspace(
    git: &GitCli,
    target_cwd: &Path,
    merged: &GitOid,
) -> Result<(), WorktreeError> {
    let Some(workspace_commit) = tree_gitlink_oid(git, target_cwd, merged, WORKSPACE_PATH)? else {
        return Ok(());
    };
    let workspace = target_cwd.join(WORKSPACE_PATH);
    if !git.try_exists(&workspace.join(".git"))? {
        return Ok(());
    }
    let current = git.try_run(&workspace, &["rev-parse", "HEAD"])?;
    if current.trimmed() != workspace_commit {
        git.try_run(&workspace, &["checkout", "--detach", &workspace_commit])?;
    }
    Ok(())
}

fn workspace_sync_handoff(source: &GitOid, landed: GitOid, error: WorktreeError) -> MergeOutcome {
    MergeOutcome::ManualGitRequired {
        source: source.clone(),
        reason: format!(
            "the merge landed {} in the target worktree, but its initialized workspace checkout could not be synchronized with the merged gitlink: {error}",
            landed.as_str()
        ),
        target: landed,
        paths: Vec::new(),
    }
}

fn tree_gitlink_oid(
    git: &GitCli,
    cwd: &Path,
    commit: &GitOid,
    path: &str,
) -> Result<Option<String>, WorktreeError> {
    let output = git.try_run(cwd, &["ls-tree", "-z", commit.as_str(), "--", path])?;
    let Some(record) = output.nul_fields().into_iter().next() else {
        return Ok(None);
    };
    let Some((metadata, listed_path)) = record.split_once('\t') else {
        return Ok(None);
    };
    if listed_path != path {
        return Ok(None);
    }
    let mut fields = metadata.split_ascii_whitespace();
    let mode = fields.next();
    let kind = fields.next();
    let oid = fields.next();
    if mode != Some("160000") || kind != Some("commit") || fields.next().is_some() {
        return Ok(None);
    }
    Ok(oid.map(str::to_string))
}

enum IndexEntry<'a> {
    Gitlink(&'a str),
    File,
}

#[derive(Default)]
struct Conflict<'a> {
    base: Option<IndexEntry<'a>>,
    target: Option<IndexEntry<'a>>,
    source: Option<IndexEntry<'a>>,
}

// Each ls-files -u -z record is mode SP oid SP stage TAB path NUL.
// Only the first tab separates fields. The rest belong to the path.
fn unmerged_entries(records: &[String]) -> Option<BTreeMap<&str, Conflict<'_>>> {
    let mut entries = BTreeMap::new();
    for record in records {
        let (metadata, path) = record.split_once('\t')?;
        let mut fields = metadata.split_ascii_whitespace();
        let mode = fields.next()?;
        let oid = fields.next()?;
        let stage = fields.next()?;
        if path.is_empty() || fields.next().is_some() {
            return None;
        }
        let conflict = entries.entry(path).or_insert_with(Conflict::default);
        let slot = match stage {
            "1" => &mut conflict.base,
            "2" => &mut conflict.target,
            "3" => &mut conflict.source,
            _ => return None,
        };
        if slot.is_some() {
            return None;
        }
        *slot = Some(match mode {
            "160000" => IndexEntry::Gitlink(oid),
            "100644" | "100755" | "120000" => IndexEntry::File,
            _ => return None,
        });
    }
    Some(entries)
}

/// Only an all-gitlink conflict with both competing commits merits nested
/// repository guidance. Resolution remains the caller's decision.
fn gitlink_conflict_report(entries: &BTreeMap<&str, Conflict<'_>>) -> Option<String> {
    use IndexEntry::Gitlink;
    let mut reports = Vec::with_capacity(entries.len());
    for (path, conflict) in entries {
        let Conflict {
            base: None | Some(Gitlink(_)),
            target: Some(Gitlink(ours)),
            source: Some(Gitlink(theirs)),
        } = conflict
        else {
            return None;
        };
        reports.push(format!("{path} (target {ours}, source {theirs})"));
    }
    Some(reports.join(", "))
}

fn branch_ref(branch: &BranchName) -> String {
    format!("refs/heads/{}", branch.as_str())
}

fn read_branch(git: &GitCli, cwd: &Path, branch: &BranchName) -> Result<GitOid, WorktreeError> {
    let reference = branch_ref(branch);
    Ok(GitOid::from_raw(
        git.try_run(cwd, &["rev-parse", "--verify", reference.as_str()])?
            .trimmed(),
    ))
}

/// Move `branch` from the value read before the merge to `result`, or describe
/// why the caller has to finish by hand. The expected old value is the whole
/// check: a branch someone else advanced during the merge fails the
/// compare-and-swap rather than losing their commit.
fn advance_branch(
    git: &GitCli,
    cwd: &Path,
    advancing: Option<(&BranchName, &GitOid)>,
    result: &GitOid,
) -> Result<(), String> {
    let Some((branch, before)) = advancing else {
        return Ok(());
    };
    let reference = branch_ref(branch);
    match git.run(
        cwd,
        &[
            "update-ref",
            reference.as_str(),
            result.as_str(),
            before.as_str(),
        ],
    ) {
        Ok(_) => Ok(()),
        Err(receipt) => Err(format!(
            "the merge landed {} in the target worktree, but branch `{}` was not advanced from \
             {}: it moved, or its ref could not be written ({})",
            result.as_str(),
            branch.as_str(),
            before.as_str(),
            receipt.stderr.trim()
        )),
    }
}

fn head(git: &GitCli, cwd: &Path) -> Result<GitOid, WorktreeError> {
    Ok(GitOid::from_raw(
        git.try_run(cwd, &["rev-parse", "HEAD"])?.trimmed(),
    ))
}

fn is_ancestor(
    git: &GitCli,
    cwd: &Path,
    possible_ancestor: &GitOid,
    descendant: &GitOid,
) -> Result<bool, WorktreeError> {
    match git.run(
        cwd,
        &[
            "merge-base",
            "--is-ancestor",
            possible_ancestor.as_str(),
            descendant.as_str(),
        ],
    ) {
        Ok(_) => Ok(true),
        Err(receipt) if receipt.exit_code == Some(1) => Ok(false),
        Err(receipt) => Err(WorktreeError::GitFailure(receipt)),
    }
}

#[cfg(test)]
mod tests {
    use super::{gitlink_conflict_report, unmerged_entries};

    fn report(records: &[String]) -> Option<String> {
        gitlink_conflict_report(&unmerged_entries(records).expect("valid stages"))
    }

    #[test]
    fn incomplete_or_mixed_stages_do_not_advise_a_gitlink_merge() {
        let mut records = vec![format!("160000 {} 2\ta", "1".repeat(40))];
        assert_eq!(report(&records), None);
        records.push(format!("160000 {} 3\ta", "2".repeat(40)));
        assert!(report(&records).is_some());
        records.push(format!("100644 {} 1\ta", "3".repeat(40)));
        assert_eq!(report(&records), None);
        records.push(records[0].clone());
        assert!(
            unmerged_entries(&records).is_none(),
            "duplicate target stage"
        );
    }

    #[test]
    fn several_gitlink_paths_require_valid_stages_for_every_path() {
        let [a_target, a_source, z_base, z_target, z_source] =
            ["1", "2", "3", "4", "5"].map(|digit| digit.repeat(40));
        // Interleave a both-added conflict at a with a three-stage conflict at z.
        let mut records = vec![
            format!("160000 {z_source} 3\tz"),
            format!("160000 {a_target} 2\ta"),
            format!("160000 {z_base} 1\tz"),
            format!("160000 {a_source} 3\ta"),
            format!("160000 {z_target} 2\tz"),
        ];
        let expected = format!(
            "a (target {a_target}, source {a_source}), z (target {z_target}, source {z_source})"
        );
        assert_eq!(report(&records), Some(expected));

        // One incomplete path suppresses guidance for the whole conflict.
        records.push(format!("160000 {a_target} 2\tm"));
        assert_eq!(report(&records), None);
    }
}
