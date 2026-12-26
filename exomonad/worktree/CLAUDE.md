# exomonad-worktree — managed worktrees, durable registry, typed repository events

**Charter.** Belongs: creating/retaining worktrees, the durable registry,
dirty-source snapshotting, HEAD-movement observation, the event journal, and
the one `git` subprocess call site. Does NOT belong: general git workflow
verbs — rebase, cherry-pick, conflict resolution (stays with coding agents
using their native tools; the one exception is the `merge` primitive
documented below), effect wiring (`tidepool-handlers`'s `WorktreeHandler`).

The Rust substrate for managed worktrees and typed repository events.
Everything here is *git truth*: creating retained worktrees, recording them so a
restart still finds them, snapshotting a dirty source without touching it,
observing HEAD movement, journalling what was observed. No effects, no JIT, no
Haskell, no agents — that separation is what lets every behaviour be tested
against a real temporary repository.

See the root `CLAUDE.md` for the project map.

## Module map

The three **frozen** modules are the shared vocabulary every other module is
written against; changing one is a cross-cutting change, not a local edit.

| Module | Owns |
|---|---|
| `id.rs` | **frozen** — opaque newtypes (`WorktreeId`, `EventId`, `GitOid`, `BranchName`, `GitRef`, `SubscriptionId`) |
| `error.rs` | **frozen** — `WorktreeError` + `DirtySummary` + `GitFailureReceipt` |
| `git.rs` | **frozen** — the ONLY `git` subprocess call site + `inspect::` helpers |
| `registry.rs` | durable `WorktreeReceipt` storage, restart lookup |
| `create.rs` | `WorktreeSpec`/`WorktreeManager` — creation, lookup, listing (incl. the dirty path) |
| `binding.rs` | exact actor memberships, access grants, and custody generations |
| `snapshot.rs` | temp-index synthetic commit + the untouched-source proof |
| `monitor.rs` | poll/reconcile, coalesced deltas, honest classification |
| `journal.rs` | durable append-only event journal (no replay) |
| `testing.rs` | `ScriptedWriter` — drives a real temp repo with plain git commands, standing in for a coding agent |

## Rules that are not negotiable here

**No general git workflow verbs.** No `rebase`, `cherry_pick`, conflict
RESOLUTION, or branch promotion. This crate's boundary is creation, lookup,
inspection, events, plus the one merge primitive below. That work belongs to
coding agents using their native tools, and the runtime observes what the
repository became. Adding a workflow verb beyond the one exception is a
design regression, not a convenience.

**The narrow exception is `merge.rs`, exposed as a `Worktree` verb.** It
provides one typed primitive to merge an exact reviewed commit into a target worktree,
abort-and-report on conflict, and never leave a half-merged tree.
`merge::try_merge` operates through the same
`GitCli` call site as everything else here, with
topology-specific `MergeOutcome` values as its typed result (a non-conflict
failure stays the ordinary `WorktreeError::GitFailure`). It IS exposed as a
`Worktree` effect verb — `WorktreeTryMerge` / Haskell `tryMerge`,
generated from `tidepool-protocol`'s schema like every other Worktree verb —
`merge.rs` is the shared definition of merge, conflict classification, and
abort. Conflict resolution and operations it does not cover remain authored
policy. The source commit must already exist in the target repository; an
optional readable branch is checked for drift before mutation. Managed actor
worktrees share the source repository's normal object and ref namespace, so a
completed candidate branch is directly reviewable and foldable without a
publication or import operation. Haskell callers reach operations outside
this boundary through the shared `Tidepool.Worktree.gitIn` helper.

**Never dirty the source working tree.** The registry root, managed worktree root,
journal, and any temporary index all live OUTSIDE the source working tree.
Managed branches use `EXOMONAD_BRANCH_PREFIX` in the shared repository;
snapshot commits use `EXOMONAD_SNAPSHOT_REF_PREFIX` in the source, deliberately
outside `refs/heads/` so they never appear in an operator's `git branch`.

**Retain first.** No deletion, no GC, no retention policy. A worktree a human
removed by hand becomes `WorktreeError::WorktreeLost`; it is never silently
recreated. Retention changes require an explicit design decision.

**One `git` call site.** Everything goes through `GitCli`, which scrubs
`GIT_DIR`/`GIT_INDEX_FILE`/`GIT_WORK_TREE` and friends out of the inherited
environment. A module that spawns `Command::new("git")` itself has bypassed the
scrub, the failure-receipt shape, and the temp-index discipline at once.

**Reconciled inspection is the only source of truth.** Not hook payloads, not
filesystem notifications, not an agent's account of what it did. Hooks, when
they exist, are a wake-up that causes a read; they are never the read.

**Observations are coalesced deltas.** The event stream is a sequence of state
deltas, not a movement log. Classification degrades to `UnknownChange` rather
than guessing. Never invent causal attribution to an agent or a model.

**The journal never replays.** A subscription registered now starts at the
journal's current end. Traceability and restart diagnosis read the journal;
handlers do not.

## Testing

Git-behaviour tests run against REAL temporary repositories — `tempfile::TempDir`,
`git init`, real commits — driven by a scripted writer (plain git commands
standing in for a coding agent). Never a mock of git. A mock proves the mock
agrees with your model of git, which is exactly the thing in doubt.

```bash
just test //exomonad/worktree:exomonad_worktree_unit_tests --exact FULL_TEST_NAME
```

This crate is GHC-free by construction. Native targets declare real Git
resources and do not need compiler worker inputs.
