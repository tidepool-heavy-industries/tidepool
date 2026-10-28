# Supplemental mechanical cleanup wave

Authorized: seven independent Sol-high implementation lanes, each in its own
worktree. Production base is `ad1d8862ed8046bbda431d2993234ea4762c55d0`; the commit
containing this contract is the dispatch base. Root owns integration and review.
Scout evidence: `/srv/swarm/evidence/inanna/g3-supplemental-scout-20261027/`.

Dispatch base: `590b3f3d6fd0ffce92ce58ad0aacb679faf2cf66`. Each completed
Sol-high scout now implements its own parcel in the worktree below. Worktrees
are under `/srv/swarm/checkouts/`; implementation evidence is under
`/srv/swarm/evidence/inanna/g3-supplemental-20261027/s01` through `s07`.

| Parcel | Worker | Worktree basename |
|---|---|---|
| S01 | `scout_build_test_hygiene` | `tidepool-g3-s01-test-inputs-20261027` |
| S02 | `scout_host_storage_hygiene` | `tidepool-g3-s02-command-key-20261027` |
| S03 | `scout_toolchain_hygiene` | `tidepool-g3-s03-world-facts-20261027` |
| S04 | `scout_actor_protocol_hygiene` | `tidepool-g3-s04-status-query-20261027` |
| S05 | `scout_haskell_hygiene` | `tidepool-g3-s05-form-options-20261027` |
| S06 | `scout_runtime_hygiene` | `tidepool-g3-s06-recovery-origin-20261027` |
| S07 | `scout_engine_hygiene` | `tidepool-g3-s07-field-view-20261027` |

The coordinator inspected each first interface and real consumer. S04 must keep
raw deserialization private so callers cannot bypass query validation. S07 must
handle invalid indices separately from valid Void fields at every migrated
consumer. S03's independent legacy-tuple encoding oracle must cover distinct
coordinates and both record-parent alternatives. These are implementation
review conditions, not final or joined acceptance.

## Common execution contract

- Read repository and nested guidance. Implement the primary option only; each
  scout's runner-up and incidental findings are separate follow-ups. Preserve
  unrelated dirty work and all existing active-writer changes.
- Send the first concrete interface and one real consumer diff before broad
  migration. Root reviews concurrently. Complete the migration and delete the
  competing positional/reclassification route; an unused new record is not done.
- Preserve public formats, ordering, errors, ownership, resource lifetimes,
  Haskell strictness/laziness and allocation behavior unless explicitly specified
  below. Escalate a semantic surprise with a concrete counterexample instead of
  silently changing the contract.
- Use existing issuer evidence and production consumers. No test-only authority
  factory, silent failure-to-empty conversion, generic string fallback or new
  registry. Incidental jank may be investigated and reported with evidence and
  confidence, but is not automatically folded into the parcel.
- Provision the worktree's Buck bind mount and use pinned setup and admitted
  build/test commands. Materialize large closures serially. Measure aggregate
  memory and scratch headroom before compilation. First review includes planned
  checks and expected resource cost; source work need not wait for another lane's
  build. No broad host/bundle test run merely because a library depends on it.
- Compile affected production and test consumers early, then run the smallest
  meaningful counted controls and appropriate compatibility/differential checks.
  Verify exact selectors at this revision. A build/listing/zero-match is not a
  test pass. Do not repeat unchanged suites without a new concern.
- Return exact base/tip, four-question acceptance (owner, deleted route,
  independent evidence, remaining uncertainty), commands/counts/artifact hashes,
  logs, and clean scoped diff. Independent and joined review remain separate.

## S01 — Native test resource inputs

Owned: `scripts/buck2-first-party.py` generic native input construction/rendering
and `scripts/tests/test_buck2_first_party.py`. Coordinate the active actor test
target's localized rows; do not overwrite them. Generated outputs may be updated
only by their generator and must not change for the same input tree.

Replace `(env, resources, worker)` with one named `RuntimeInputs` whose scalar
`env`, path `resource_env`, declared `resources` and worker flag are issued
directly. Migrate compiler-service and roughly 30 renderer callers. Delete
`NATIVE_RESOURCE_ENV_KEYS` and its later move/reclassification loop. Retain
`build/rust/defs.bzl` and `isolated-libtest.py` as execution owners. Host group
record conversion is optional only where needed to remove the old route; no
fixture-qualification or resource-policy expansion.

Gate: byte-identical generated BUCK/target roster, all projections identical,
fresh arbitrary resource key classified at issuance without a whitelist edit,
rooted-service loader omissions and runner resource forwarding preserved.
Use `//scripts:native_workflow_tests` and relevant generator assertions from
the scout; inspect emitted output in addition to passing unit counts.

## S02 — Command allocation key

Owned: `exomonad/node/src/command_resources.rs`, `command_resources/queue.rs`,
and queue tests. Replace private `(String, String)` identity with
`CommandKey { producer, command }`; raw ingress remains validated once by the
owning constructor. Migrate queue/state/replay/path/log projections and delete
the alias and positional reads. Persisted event fields and service public API
stay unchanged. Do not collapse observation indexes with distinct domains.

Gate: identical journal bytes and `<root>/<producer>/<command>` paths, generated
queue histories, changed-budget refusal, recovered allocation, epoch fence and
same-lease retry. Use the scout's four exact `exomonad-node` tests after affected
targets compile. The incidental malformed allocation-path replay gap requires
a separate counterexample/repair proposal; naming the key does not fix it.

## S03 — World binding snapshot facts

Owned: `tidepool/toolchain/src/compiler_world.rs` snapshot fact declaration,
cold/incremental constructors, named consumers and local tests. Native selection
and the active compiler inventory mechanisms are out of scope.

Replace nested `WorldBindingSnapshotFact` positional fields with a named record,
using existing symbol identity types. Keep the exact old nested sequence codec
at the wire edge via explicit serialization/deserialization; ordinary derived
struct serialization is forbidden here. Consolidate duplicate fact construction
without inferring or widening owner authority. Delete internal tuple projections.

Gate: old tuple versus new record byte/CID equality with distinct coordinates,
old-byte decoding, cold/incremental equivalence, metadata budget, wrong-row and
crossed-owner refusal. Compile toolchain consumers; run the focused metadata
control and declared World type/reference history targets from the scout with
their compiler resources. No wire-version change.

## S04 — Parsed status query and typed operation cursor

Owned: `exomonad/actor/src/status_tool.rs`, localized status branches in
`resident_actor.rs` and `resident_actor/owned_workbench.rs`, and operation paging
in `resident_actor/workbench_ledger.rs`. Reserve those functions with the active
terminal and cleanup writers; do not rewrite their neighboring mechanisms.

One validated parsed query supplies view, exact operation and cursor to both
execution paths. Delete `operation`/`operation_after` reparsing and cursor
enum-to-bool-to-enum conversion. The ledger issues typed stage from actual
provider finalization. Explicitly preserve Unfinalized-before-Retained ordering;
provider finalization is not Store delivery or cleanup confirmation.

Gate: schema/null normalization, full identity refusal, 81-entry paging and
cursor round-trip/rendering, page size 32 and exclusive cursor semantics.
Run the scout's three exact actor cases and a real presentation assertion;
compile directly affected actor/host consumers without changing their resources.

## S05 — Form selections retain payloads

Owned: `bridge/haskell/lib/Tidepool/Form/Wire.hs` and adjacent `FormViewTest.hs`.
Build the offered sequence once with issued `oN` IDs and retained lazy options
or compiled branches. Selection returns the associated payload, not an integer
used to reconstruct it. Delete `optionIndex`, five `!!` uses and repeated index
association in decode/render/refinement. Enumerating once to issue existing IDs
is legitimate. Keep public Form/PreparedForm and Rust wire consumers unchanged.

Gate: identical descriptor/seed/option order, duplicate previews with distinct
payloads, invalid/duplicate identity behavior, offered ordering, selected branch
render/refinement, and unevaluated inactive validators. Preserve existing lazy
fields; no strict map of compiled branches. Compile and run nonempty `form-view`
selection under `//bridge/haskell:display_tree_test` and existing independent
generated oracle. Add only missing controls needed by the changed mechanism.

## S06 — Recovery attachment origin

Owned: runtime `newrecovery_v2.rs`, `recovery_hydration.rs`, the localized
`DurableDeclarationGraph` fields in `session/mod.rs`, and direct snapshot tests.
Coordinate `mod.rs` with cleanup writer; no admission/checkpoint changes.

Replace `(RecoveryGraph, RecoveryDomainState, bool)` with a named loaded-domain
result and `DomainAttachOrigin::{Created, Existing}`. Carry that issued fact
through hydration; delete `attached_existing_domain: bool`. Do not infer origin
by querying the database after creation. Preserve public RecoveredDomainPresence,
all persisted schemas, errors and ownership/move order.

Gate: Created -> Absent; Existing without public owners -> Empty; Existing with
owners -> Published. Compile runtime and affected host tests. Run the scout's
snapshot-format refusal and two actual host recovery consumers, with exact counts
and declared resources; no generic recovery-store redesign.

## S07 — Descriptor-owned logical field view

Owned: `tidepool/heap/src/execution_descriptor.rs` field access and actual field
selection/addressing call sites in codegen prepared_program and descriptor_bridge.
Keep canonical `StorageLayout::for_reps` and wire CheckedLayout unchanged.

Add one borrowed named field view issued by ObjectDescriptor: existing field
representation plus checked object-relative offset. Migrate repeated logical
index -> stored field -> payload offset chains. Preserve distinction between an
out-of-range index and a valid Void slot. Do not migrate cardinality-only users
or remove legitimate layout APIs. No layout-vector clones, per-access allocation,
new cache, ABI change or unrelated u32/i32 overflow-policy revision.

Gate: same mapping, representation/width/alignment/offset, managed roots and
allocation extent; independent mixed/Void layout checks, marshal/refusal controls,
native image/load/store and observation consumers. Compile repr/heap/codegen
production and test targets; run the scout's three exact controls and declared
`//bridge/haskell:corpus_usertypes_contract_test` GHC differential gate. Inspect
generated code implications; do not assert speed improvement without measurement.
Root reviews the accessor and one emitter/one observation caller before the
remaining migration because this parcel crosses native consumers.
