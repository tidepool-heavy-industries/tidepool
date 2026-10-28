# Checkpoint custody: constructor and completion corrections

Integration reference: `ad1d8862ed`; inspected cleanup checkout HEAD
`c9589cffe3fc0c94f49e79174410a79ed0bb2f65` plus uncommitted work.
This is a source review and implementation direction, not executed acceptance.
Inspected `admission.rs` SHA-256:
`23ba8884408cd40703dabb60632659103202868f157b5f472b4c7c7f9c49f021`;
`lineage.rs`: `02fd5d66df4f2c6f5c46c94da3b2b4a3b7f1ffa29ec0588d0ea41214ffbf5216`.
The worker owns ongoing edits; these hashes identify the reviewed snapshot.

## Accepted corrections

1. **Two captures, no ordering-sensitive disposal lease.** Mint A and B from
   the same parent under the exclusive capture checkout. These are isolated
   ScopeTree roots with a common captured source, not lexical child nodes.
   `mint_detached_scope_with_selection` copies declaration tip, source context
   and binding selection; test their equivalence and retained prerequisites.
   A is the token's explicitly disposed scope; B survives token release for
   already admitted children. Delete A's `RuntimeLexicalScopeLease` entirely.
   Its Drop currently queues lexical/original-source retirement, including when
   no explicit disposal receipt exists. After explicit retirement it also queues
   redundant work. `RuntimeScopeDisposal` itself can be the opaque affine
   capability with stored OwnerStamp, scope and optional receipt; another token
   wrapper or registry needs an additional demonstrated invariant.
2. **Capture issuance and cleanup authentication are different operations.**
   A newly minted disposal capability records its issuer and epoch once.
   Cleanup validates that stored stamp; it never refreshes a stale capability
   from the current owner. The prior blanket prohibition on `OwnerStamp::capture`
   must not force fresh disposal authority through a lexical lease. Library-free
   PersistentSession capture remains supported. Exact actor session routing and
   any optional library identity are checked at the resident/registry boundary;
   do not invent a SessionId just to issue native disposal authority.
3. **Register before crossing an asynchronous result boundary.** An inert affine
   A capability must not be returned from a blocking capture checkout and await
   later registry insertion: cancellation can discard that result. The same
   checkout mints A/B and inserts the pending obligation in the existing registry,
   then returns the typed checkpoint token. Subsequent host attachment updates
   the pending record. No callback-based authority factory or second registry.
4. **Metadata is not capsule custody.** Remove Arc B from cloneable CheckpointLease
   metadata, previews and installation metadata. The registry owns B while the
   token permits claims; each successful claim receives a distinct owned spawn
   handoff under the same lock that linearizes release. Consume that handoff at
   the successful child source-adoption boundary, with existing placement custody
   owning failure/cancellation cleanup.
5. **Preserve phase-specific retention.** Pending checkpoint publication is not
   itself published session retention. For active registry records, retain on
   Published or Failed with unresolved disposal. Shutdown first marks pending
   issuer checkpoints Failed, so a timed-out cleanup remains protected. Do not
   change the old Pending test to true merely to match a broader predicate.
   Released records separately retain unresolved A disposal or admitted B shares.

## Refinements to Argon's diagnosis

The actual CapturedSpawn path stays on the same session and issues a fresh
unscoped World dependency. Reminting C initially records Weak B prerequisites;
successful notebook adoption replaces that unleased record with the actual
source issuer. The inspected intermediate consumers do not upgrade Weak B.
Therefore immediate post-remint B drop is **not a demonstrated failure** on
that production path. Dropping after successful `adopt_final_source_scope`
expresses the completed transfer directly and avoids relying on those transient
details. Do not generalize it to Generation/already-scoped dependencies without
their own transfer proof.

The source-confirmed extra holders are child behavior and installation/attachment
metadata. Runtime PersistentSession does not store the actor-layer
LocalResidentInstallation type; the host installation projects its needed fields.
The leak diagnosis should name the actual holders, not assert that layering.

## Open completion owner: dedicated session teardown

Weak B strong-count zero means the last share was dropped, not that the queued
runtime retirement ran. It can be a liveness observation, never a physical
cleanup receipt. A confirmed A receipt likewise says nothing about B.

There is a concrete continuation gap: shutdown times out while the blocking
checkpoint cleanup still owns a claim; stopped sees pending retention and
`retire_child_session(session, true)` returns before registering its cleanup
worker. The blocking checkout later retires A, reaps and confirms, but no session
teardown continuation was installed. An ordinary release after the last actor
stops is not a sufficient reproducer because that release itself needs an actor.

Use this timeout/late-completion history to specify the repair through the
existing PendingChildTeardown and checkpoint obligation owners. Do not merely
call `retire_child_session(false)` on completion: current live actors, admitted
child launches, B custody and queued physical release still need authenticated
checks. The exact wake/retention transfer is held for joint review. Capture and
disposal repairs may proceed while that bounded continuation design is reviewed.

## Acceptance still required

- Real delayed-child history: release A before workspace completion, then adopt
  both children; metadata observers must not extend B's lifetime.
- Constructor controls: identical captured facts, separate A/B identities and
  prerequisites, library-free capture, and dropping an unconsumed disposal
  capability must not silently enqueue A retirement.
- Foreign owner, stale epoch, failed checkout and unwind retain the same affine
  obligation; confirmation requires its actual runtime receipt and final reap.
- A dropped async capture waiter cannot lose the registry's pending obligation.
- Late blocking cleanup after shutdown timeout triggers eventual dedicated-session
  teardown through its owner, without an unrelated observer checkout. A live or
  newly admitted child remains protected; last-share drop alone is not success.

Independent source trace is retained in
`/srv/swarm/evidence/inanna/g3-foundations-20261027/checkpoint-custody-independent-round2.md`.
Neither the earlier host-lease 4/4 gate nor compilation of this WIP qualifies
these checkpoint histories.
