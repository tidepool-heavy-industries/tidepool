# Compiler recovery ownership and shared evidence

Approved implementation base: `d40974e58b12b41938fbe57112cc7fb7898fe738`.
Qualified comparison runtime: `605bd9c8e529a4e76ed4522fad72e8bc9a293c9e`.
Baseline evidence: `/srv/swarm/evidence/inanna/product-construction-wave-20261103`.

## Decisions

Ownership consolidation and a shared module type-evidence plan are required,
not deferred pending profiling. Preserve supported behavior, wire formats,
authority checks, resource limits and typed refusals. No speedup is promised.

Consecutive measured World cells reconstruct 698 matching package components
with different defining-context issuers. Cold Effects.Core projection allocates
4.89 GB; warm recovery still allocates 3.21 GB. Nested measurements overlap.
Repeated constructor construction is confirmed; its allocation share is unknown.
RSS is distinct from live heap and RTS reserved memory.

## Recovery ownership

- One immutable package checkpoint belongs to the actual boot/NameCache owner.
  Per-version immutable HOME slices replace broad retained recovery contexts.
  Mutable workspaces remain operation-local. Freeze nested caches too, retaining
  completed entries only, never Loading cells.
- Preserve real HMI knots, executable epochs, version/context/site keys and
  canonical OriginalVersion associations. Package checkpoint eligibility requires
  fixed package ownership and independence from request HOME/resolver/authority
  inputs; module membership or zero site count alone is insufficient. Unproven
  entries remain local. Merge additions into the current checkpoint without
  erasing newer facts or combining incompatible defining contexts.
- Freeze after late projection/recovery additions. Artifact writers issue opaque
  materialized-output receipts; they do not themselves publish recovery.
  CompilerRequest owns closed source/turn/preview terminal operations, including
  final validation, session-binding and response writes. Claim once before effects;
  failed finalization cannot re-enter promotion. Publish last, after preparing the
  complete new immutable state. Normally returned refusals are not success.
- Successful private World stages issue continuation snapshots; full commit follows
  all required output. Compiler-only and observation routes have explicit terminals.
  END remains restore/release. Earlier successful publications survive later failure.
- Delete superseded broad-context selection/publication routes and migrate tests.

## Shared module evidence

Issue a private lazy plan for the actual prepared module, resolver, target and
exact projection context. Share symbolic node recipes and occurrence-bound checked
physical declarations. Select reachable evidence before forcing it. Do not key
evidence solely by Module, Name or Unique.

Group conflict indexes, IDs, ordering, rollback, opacity decisions, arena limits
and rebasing remain local. Validate selected conflicts before representation
rollback. STG-origin physical declarations retain independent validation.
Unselected malformed evidence and site-free graph payloads remain unforced.
This is not a whole STG redesign or a global projection cache.

## Persona repairs

Add structural lazy Display for FileReference, Publication and CommitOutcome,
including full versions, paths and durability distinctions. Clarify NameQuery
construction in the canonical Persona guide with the existing compiled fixture
and source-equality control. Document Replies and Watches through the existing
catalogue without generating new declarations or widening effect inventories.
Do not edit completed run workspaces or the shared-source pin.

## Ownership and integration

- Recovery: compiler_cost_architecture; separate recovery-ownership checkout.
- Shared evidence: compiler_edit_cost_scout; separate module-evidence checkout.
- Persona: ergonomics_file_plan; separate ergonomics checkout.
- Coordinator: terminal-boundary review, integrated compilation, independent
  adversarial review and exact-bundle qualification.

Recovery and projection workers coordinate the cache snapshot API in
ExecutionProjection. Preserve unrelated integration WIP. Current scratch is only
19 GiB free; use measured admission and the warm integration outputs for early
joined compilation rather than duplicating cold builds. Do not delete caches.

## Acceptance

Compile affected normal/test consumers early. Test cross-route package reuse,
universe isolation, changed authority, separate physical contexts, SOURCE cycles,
epoch rotation, late growth, failure/cancellation and once-only terminal effects.
Verify unrelated cache-owner release while retaining genuine HMI dependencies.

Compare shared-evidence typed products and exact CBOR with independent selection
controls; include generated overlapping groups, both conflict orders, rollback,
unselected poison, site-free laziness, local ordering and context isolation.
Retain sensitivity mutations for missing checkpoint forwarding and wrong selection.
Run affected compiler suites, required GHC corpus and focused hosted ergonomics.

Measure package issuer/component reuse, completed additions, unique plan facts
versus group demands, allocation/CPU/GC, owner counts, major live heap, RTS capacity,
RSS and rotation separately. No production forced-GC policy. Sampling covers the
whole measured run or reports an explicit gap.

Qualify the final production bundle with the five-cell rejection/recovery history,
interleaved matched baseline/candidate measurements, and a fresh Persona/DeepSeek
exploration through its own findings report and confirmed cleanup. Component
passes alone do not establish release readiness.
