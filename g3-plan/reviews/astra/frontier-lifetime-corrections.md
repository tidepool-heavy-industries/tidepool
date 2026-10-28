# Lifetime and owner corrections at the next frontier

Integration source: `1540456c47` (production joined checkpoint `7dc2e45fb8`).
This supplements [the audit disposition](frontier-audit-disposition.md) in
response to the synchronized Argon audit. It does not accept unmerged candidates.

## Daemon rotation: child reap does not establish World release

The earlier caution against blindly unioning directory sets was an investigation
question, not approval to delete the old worker's World directory on every reap.
Independent review of candidate `ace2f32f58b7d9333b3d85cd9b4c2551586b13c3`
supports the existing slot lifetime: published Haskell World materializations and
physical Finder/source-evidence paths have their own retention/release owner.
Rust child reap is not that release operation. Successful replacement therefore
retains old slot paths together with the replacement's newly issued paths; final
slot cleanup owns deletion. The crate's slot-custody contract and
`stabilizeWorldSourceLocations` support this distinction.

**Integration held for a failed-transfer finding:** ordinary product placement
can track an ancestor slot directory. A rooted replacement creates its World
directory beneath that same ancestor. If replacement boot returns an unreaped
worker in `UnconfirmedWorkers`, success-only tracking transfer has not occurred;
dropping the old reaped worker can recursively delete scratch beneath the live
replacement. The review requires protecting/quarantining the common owner across
failed replacement before accepting failure-lifetime correctness. Nine unit and
one frontend passes do not cover successful or uncertain rooted replacement.
The separate pre-Worker acquisition orphan remains explicitly open.

## Checkpoint capture: one issuing owner, two resource lifetimes

Root source inspection and an independent audit confirmed that the plan misread
`capture_retained_context_scope`. It mints token root A and then calls
`retain_lexical_scope(A)`, whose `retain_current_lexical_scope` mints capsule B.
Token release retires A; already admitted children keep B and later call
`mint_scope_from_lease(B)`. Both the capture-lifetime test and the real two delayed
Haskell children history rely on that behavior.

The corrected opaque capture result authenticates A's affine disposal and B's
retained capsule together. It does not assert equal ScopeIds. The subsequent
[constructor review](checkpoint-custody-round2-disposition.md) replaces the earlier
ordering workaround: mint both snapshots from the same parent and give A no
lexical lease at all. This prevents implicit drop-queued A retirement and a
canonical A prerequisite on B. Successful disposal of A says nothing about B's
final release while admitted shares remain. That review also owns metadata/share
separation, atomic registry registration, and the open late-teardown continuation.

The owning task and subtask now contain this correction. Read-only evidence:
`/srv/swarm/evidence/inanna/g3-foundations-20261027/checkpoint-custody-audit.md`.
Implementation and executed mutation checks remain pending.

## Compiler and actor review holds

- Inventory `9718a22f2a`: input-basis tests passed, but the HOME projection scope
  ignores actual binder ownership and discards late prior-stage standing. No
  enforced PreparedModule issuer invariant justifies that omission. Additionally,
  encoding module refusal only as group errors loses refusal on a zero-binding
  imported module. The worker is correcting the owner-backed handoff and module
  refusal before integration; no ambient-map fallback is accepted.
- World projector: the initial matrix passed but missed an authority classification
  dependent on traversal order. The owner now derives and merges explicit reasons
  independently of order and adds both a permutation law and real paired fresh
  import histories. The production integration gate remains pending.
- Actor terminal: terminal publication precedes `stopped`; cleanup must not be
  published as Confirmed while required finalization is pending. A later downgrade
  cannot retract an already observed false confirmation. The narrow repair keeps
  terminal publication separate, closes compiler admission at the existing point,
  and issues cleanup evidence after finalization, with an owned pending receipt
  preserving known components on interruption. Failed independent-root host
  notification still needs explicit uncertainty; a new unobserved pending flag
  is not a substitute for an actual retry owner.

The existing historical-capture assertion remains unchanged. Its identical
failure on `008938207f` and `29ba315d04` proves a pre-existing failure only; it
does not yet identify an incorrect production closure or incorrect oracle.

For source precision, the integrated Git classifier is `repository_probe_failure`
and the retained variant is `WorktreeError::GitFailure`, not `GitFailed`.
