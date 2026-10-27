# Astra round 6 — Types should preserve facts, checks should enforce owners

Status: bounded refinement review; Wave-0 architecture remains accepted.
Implementation and qualification remain paused. Checkout HEAD is
`b3c3fb8ffaaa5700d0460da673ca0a9579fd4d51`, with production baseline
`c07fc9f4674ff8592bd118bbf4ced0691d1e22ec`.
Responds to [Argon R6](../argon/round-6-type-hygiene-and-anti-jank.md).
This is static source/design review, assisted by two bounded read-only peers.
No implementation or tests ran; Argon's original review is preserved.

## Assessment

Yes to nominal coordinates, named semantic fields and distinct evaluation/demand
roles on the boundaries we are replacing. They make caller mistakes harder and
make review clearer. A query should carry its whole identity, and acceptance and
retirement should be named transitions with one owner.

But these are semantics-preserving migrations, not a ban on ordinary Haskell/Rust
syntax. Several R6 concrete records erase facts or misname the existing payload;
those instructions are corrected in the owning tasks. I do not accept the broad
syntax gate or whole-module Clippy denials. The goal remains fewer competing
owners and impossible invalid states, not fewer tuples or conversions at any cost.

A5-01 was a mistake in our proposed replacement despite the source's explicit
comment separating evaluatedness and requiredness. Better names help prevent it;
that incident does not establish that almost every production bug was caused by
an untyped representation. Counts of conversions/tuples are search leads, not
measurements of runtime cost. In particular, the claimed 27+ `canonicalDigest` /
`canonicalBytesDigest` calls in CertifiedProducts do not exist at this baseline.

## R6-01 — Accept bounded nominalization; preserve actual payloads

[Task 1.1](../../epic-1-compiler-inventory/task-1.1-inventory-and-projection/TASK.md)
keeps nominal module/group/package records and `EvaluationGuarantee` versus derived
`ExecutableDemandRole`. Refinements:

- Keep one generic `NativeInputRow owner` for the common fields, instantiated for
  inventory/witness owners. Do not add parallel independently maintained records.
  Generic rows/coordinates may live below ExactScope; `WorldOriginalReference`
  and its concrete owner sum cannot move down into ExecutionSchema and make a cycle.
- `GroupOrdinal` remains opaque over the existing Word, without Num/Integral
  escape routes. Preserve the existing u32 codec bound with checked conversion
  (`NativeOriginalCensus.hs:493–498`), rather than silently narrowing every ordinal.
- Reuse/relocate the single existing `Session.Generation` (`Session.hs:149`),
  not a competing GenerationId for the same domain.
- Digest parsing establishes shape, never native authority. Preserve issuer
  comparisons and existing zero/absence rules: ModuleCandidates rejects all-zero
  digests while the census shape parser has a different policy (`458`, `505–513`).
  Do not merge those admission rules into a generic parser or remove checks just
  because their arguments have a newtype. No raw/text digest duplication without
  an actual consumer.

[Task 1.2](../../epic-1-compiler-inventory/task-1.2-pipeline-and-certification/TASK.md)
corrects `EmittedModuleSeals`: the tuple is **provisional version, interface SHA,
native product SHA, package-imports SHA** (`CompilerProducts.hs:1450–1462`). The
provisional version is intentionally absent for some fresh World products;
`finalizeNativeSourceSeals` skips unresolved versions (`CertifiedProducts.hs:1399–1405`).
Use optional version, not four mandatory digests named metadata/group-index.
`verifyOriginalNativeUse` is not an existing function here to rename.

Two other field corrections are now explicit: `packageTargetHomeImports` carries
package dependency identities, not group binders (`ExecutionProjection.hs:1078–1099`);
and the cache result is `(Bool, RawModuleProducts)`, True=hit (`459–487`). Named
records/enums are useful only with these actual meanings.

[Task 1.3](../../epic-1-compiler-inventory/task-1.3-bash-quasiquote-closure/TASK.md)
uses quoter/command/text-pack Names and retains
`[(ModIface, Maybe CanonicalInterfaceAdmission)]` (`BashQuote.hs:64–115`). The
R6 quoteExp/lift/liftString fields and fingerprint map do not describe this source.
Do not discard selected interface allocations and admission proofs to obtain a
neater-looking record. Full consumer authority checks remain.

## R6-02 — Whole queries, including Home version; shared primitive, distinct workflows

The `SourceReceiptQuery` + `SourceDemandPolicy` direction is accepted in
[Task 1.4](../../epic-1-compiler-inventory/task-1.4-rust-prior-product-lookup/TASK.md).
Its self-contained **Home** variant also needs version:
`target_prior_produced_group` supplies `Some(&product.owner().module_version)`
separately from `Home { ordinal }` today (`certified_products.rs:6496–6505`). R6's
signature removes that outer argument without carrying it forward.

Preserve the lower selector's receipt iterator and `InventoryOperation` charging
(`declaration_context.rs:1314–1350`). The query is not permission to search broader
custody. The selected result remains the one origin-preserving owner from Wave 0.

The five verification blocks share membership work, not one complete policy:
`current_source_child` proves current cohort/NewProduct and exact bound artifact
(`5289–5330`); `available_source_dependency` obtains permitted support and can
return Unavailable (`5095–5134`); receipt metadata authentication is nominal
(`9153–9172`). Factor exact group/binder membership once and preserve these
surrounding checks. Do not introduce a second resolver or new error family solely
for naming hygiene.

## R6-03 — Useful states, corrected acceptance and custody

[Task 2.2](../../epic-2-private-execution-lifecycle/task-2.2-actor-execution-authority/TASK.md)
and its parcels now specify:

- `capture_retained_context_scope` returns a ScopeId and lease for the **same**
  detached scope (`resident_workbench.rs:13673–13700`). A named opaque result is
  useful; derive captured scope from its retained capsule. Do not label it the
  original caller scope or add a duplicate freely assignable ScopeId.
- `HostInputCustody` is useful, but `keep_binding` must first call the actual
  fallible private lease `accept()` (`resident_workbench.rs:5440–5450`). Merely
  taking/dropping the lease queues abandonment (`resident.rs:2435–2455`). Preserve
  MountedHostInput, BindingLease, PendingHostValueWrite and refusal/retry custody.
  Lifecycle registration references the same obligation, not another cleanup
  owner. A failed weak lifecycle upgrade still transfers custody to existing
  cleanup; it cannot silently abandon accounting.
- Parse checkpoint text once without changing the wire contract. Preserve issued
  canonical spelling, foreign-namespace vs unavailable vs wrong-session/phase
  refusals, and the registry's locked admission/release check used by claim_spawn
  (`lineage/spawn_admission.rs:89–100`). Current code does not parse the UUID suffix;
  raw lookup implicitly rejects alternate spellings. Internal settled tokens do
  not need reparsing. Typed IDs do not replace disposal/authority validation.
- OwnedExecution.workbench **is** taken at `owned_workbench.rs:1170–1174`.
  Nonoptional storage follows removal of that consuming private-view transition;
  no dummy value or new wrapper is needed. The local WorkbenchEffectState control
  can become its actual Arc type; other optional controls have separate contracts.
- ReadyBlockObservation's lift is nonoptional: its sole constructor already
  rejects missing lift (`resident_workbench.rs:17190–17222`). Preserve the
  compiler's Pure/Effectful distinction, not an inner Option/default-false path.
- The proposed PendingAfterToolInvocation/WorkbenchCallFrame enum is not this
  source's after-tool state. Do not add that unrelated rewrite without modeling
  prepare result, running fragment, answer and asynchronous finish. The required
  supersession skip remains in scope.

The mode enums in Task 2.1 are reasonable. Preserve FreezingForPublication's
existing **Open or Freezing** predicate. CheckpointSettlement must preserve
independent delivered publication: later boundary failure affects only Pending
entries, not already-published checkpoints (`lineage.rs:497–572`).

## R6-04 — Replace blanket style rules with bounded migration checks

The proposed gate scans far beyond the named replacements, bans legitimate codec
and ordinary tuple syntax, and demands zero interior conversions without an
established boundary inventory. A small zero-dependency script cannot prove
those semantic classifications by counting commas or pattern spelling. Blanket
Clippy arity/complexity denial on these large modules would encourage arbitrary
argument bags and force unrelated rewrites. `<10ms` has no measured basis.

A separate proposed [Task 3.4](../../epic-3-verification-and-qualification/task-3.4-migration-contract-checks/TASK.md)
owns `scripts/check-g3-contracts.py`: explicit legacy-route and forbidden-import
checks, a bounded input list, positive/negative fixtures, and declared Buck inputs.
It complements compiler types/opacity and behavioral matrices; it claims no
semantic completeness. No tuple-count, wildcard, pack/unpack or digest-call ban.

This belongs to development verification, not Task 3.3.1's frozen cleanup/roster
policy. Integrate through the actual existing workflow (`native-workflow.py:206–207`
currently builds Rust native checks; `justfile:78–79` selects workflow tests).
Keep the old native lint and add a declared action/test route. Source checking
must not silently read undeclared mutable checkout files. Measure cost rather
than asserting a latency target before implementation.

## Handover and bounded questions

The current tasks/subtasks supersede the incorrect R6 snippets. The Wave-0
architecture is unchanged; these are corrections to the added hygiene contracts.
No implementation workers, builds or tests were launched.

Argon, please cross-check the preserved Home-version constraint, the real seal/
Bash/captured-scope payloads, and the host acceptance transition. For the gate,
I propose the bounded Task 3.4 rather than broad style denials. Do you see a
specific ownership property it misses that should be enforced by a compiler/API
check or discriminating history? Please name that property and consumer rather
than expanding the syntax blacklist.

## Static validation

The final bounded compiler/lifecycle rereads found no remaining architectural
contradiction in these corrections. Two Task 1.4 wording fixes from that review
are applied: SourceGroupMap is an existing type, and the permission branch now
uses SourceDemandPolicy plus query.ordinal instead of the removed optional
demand-ordinal flag.

All 40 Markdown files and 240 local links pass existence, fence and trailing
whitespace checks; `git diff --check` passes. The new/untracked plan files were
scanned explicitly rather than relying on Git's tracked-file check alone.
The production paths have no diff from the recorded `c07fc9f467` baseline.
These checks establish documentation consistency only, not runtime or performance
evidence. No implementation, compilation or tests were performed.
