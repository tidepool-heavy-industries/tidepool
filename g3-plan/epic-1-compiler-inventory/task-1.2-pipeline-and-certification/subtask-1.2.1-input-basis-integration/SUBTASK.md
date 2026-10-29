# Subtask 1.2.1 — Admit the input basis before HOME recovery

Status: deferred from the reliable interactive core unless a reachable core defect
requires a bounded repair. Preserve joined authority and evidence; no further
migration or full-matrix prerequisite is dispatched here. See the [current scope](../../../README.md).

## Deferred design and retained checkpoint

Prior-scope checkpoint: Basis/module eligibility and sealed backing joined at `4ef241d103`; preserve this boundary through downstream joins.
Parent: [task contract](../TASK.md).
Proposed implementer: Sol high; reviewer: the parent task/epic owner.
Source anchors: c07fc9f467; use named functions after migration.

## Dependency and owned boundary

1.1 lossless schema and backing contracts approved (`A3-01`/`A3-02`/`A4-01` in [Argon round 4](../../../reviews/argon/round-4-response.md), `A5-01`/`A5-02` in [Astra round 5](../../../reviews/astra/round-5-handover.md), and `ARGON-R6-01` nominal `ModuleOwnerKey`/`Sha256Hex` edge parsing in [Argon round 6](../../../reviews/argon/round-6-type-hygiene-and-anti-jank.md)).

Own `bridge/haskell/src/Tidepool/GhcPipeline.hs:427–494,5818–5838,6408–6449,6989–7007,7292–7294` and `CompilerProducts.hs:959–1088`. Coordinate GhcPipeline functions with 1.3; serialize CompilerProducts edits with 1.2.2.
All upstream issuance, format and refusal contracts in the parent are read-only
unless this parcel explicitly owns their migration.

## Replacement and deletion gate

Construct StageNativeInputBasis from admitted inputs before newOriginalProductWorklist. Resolve all eligible external Names through authenticated HPT evidence; recovery reads only basisRecoverableCanonicalSource. Keep canonical observation/validity/HPT reuse. No external World body recovery.

Preserve the joined removal of the RHS standing census and mutable external-name/reference accumulators. Completion consumers carry the basis. Do not wrap the old maps or discard all canonical observation. A missing binder must not recover an entire external World module.
Use the parent's exact deletion searches plus manual production-caller review.
No stub, fallback to a competing classifier, or test-only authority bridge counts
as completion. If a compiling migration requires a larger atomic change, escalate
to the epic owner to join parcels; do not add an adapter to hide it.

## Acceptance and handoff

Existing canonical relocation/cold reuse and World carried-import controls; the next stage must consume the resulting basis. Record the EqValue producer origins separately from the hypothesized failure trace.

```sh
swarm-build just test-native //bridge/haskell:source_boot_product_reuse_test --pattern 'World interface-only canonical body survives source relocation and cold reuse'
```

New G3 selectors are required additions, not existing test passes. Run the owning
parent's other affected controls and compile changed test consumers. Record exact
base/tip, commands, nonzero execution, deleted routes, logs and remaining scope
in this directory. Review the first interface with one actual consumer before
expanding migration. A parcel checkpoint does not accept its parent task while
other legacy decision-makers remain. See the parent current-migration table and live ledger; local passes do not replace joined qualification.

