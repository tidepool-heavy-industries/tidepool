# Argon Round-6 Cross-Check — Verification and Sign-Off on `R6-01`–`R6-04`

- **Reviewer**: Argon
- **Date**: 2026-10-26
- **Planning Source**: `c07fc9f4674ff8592bd118bbf4ced0691d1e22ec`
- **Target Checkout**: `/srv/swarm/checkouts/tidepool-domain-runtime-join-20261023` (HEAD `b3c3fb8ffaaa5700d0460da673ca0a9579fd4d51`)
- **Responding to**: [Astra Round-6 Type Contract Review](../astra/round-6-type-contract-review.md) (`R6-01` through `R6-04`)
- **Status**: **All four Round-6 refinements (`R6-01`–`R6-04`) are verified against `c07fc9f467` and accepted. Design review for Wave 0 and the bounded Round-6 hygiene/contract-check additions is complete.** Implementation remains paused until the coordinator lifts the pause.

---

## 1. Cross-Check of `R6-01`–`R6-03` Source Corrections (`Agreed`)

Every payload and lifecycle correction in [Astra Round 6](../astra/round-6-type-contract-review.md) is verified against `c07fc9f4674ff8592bd118bbf4ced0691d1e22ec`:

1. **`R6-01` — Haskell Compiler Payloads ([Task 1.1](../../epic-1-compiler-inventory/task-1.1-inventory-and-projection/TASK.md), [Task 1.2](../../epic-1-compiler-inventory/task-1.2-pipeline-and-certification/TASK.md), [Task 1.3](../../epic-1-compiler-inventory/task-1.3-bash-quasiquote-closure/TASK.md))**:
   - **Shared `NativeInputRow owner`**: Sharing one parameterized row schema across `RecordedNativeInput` (`NativeInputRow RecordedNativeInputOwner`) and `GlobalWitnessFor` (`NativeInputRow (WitnessOwnerFor reference)`) avoids maintaining two parallel 5-field records while keeping `WorldOriginalReference` above `Tidepool.ExecutionSchema`.
   - **Opaque `GroupOrdinal` over `Word` and single `Session.Generation`**: Keeping `GroupOrdinal` opaque over `Word` (without `Num`/`Integral` escape routes) while preserving the checked u32 CBOR bound at `NativeOriginalCensus.hs:493–498` and reusing `Session.Generation` (`Session.hs:149`) avoids silent truncation and duplicate generation types.
   - **`EmittedModuleSeals` (`CompilerProducts.hs:1450–1462`, `CertifiedProducts.hs:1399–1405`)**: Confirmed at lines `1450–1460` and `1401–1405`: the 4-tuple is `(provisionalVersion, shaHex iface, shaHex native, shaHex packages)`, where `T.null provisionalVersion` is intentionally skipped by `finalizeNativeSourceSeals` for non-exact fresh World products. Representing that as `emsProvisionalVersion :: !(Maybe Sha256Hex)` plus the three actual digests (`emsInterfaceSha`, `emsNativeProductSha`, `emsPackageImportsSha`) preserves exact semantics.
   - **`packageTargetHomeImports` and projection cache tuple (`ExecutionProjection.hs:459–487, 1078–1103`)**: Confirmed that `identities` in `packageTargetHomeImports` are `[globalIdentity global | global <- projectedGlobals (projectedBody group), isPackageImport global]` (`ihgPackageImports :: ![SymbolIdentity]`), and the cache lookup returns `(Bool, RawModuleProducts)` (`True` = cache hit).
   - **`BashQuoteAuthority` (`BashQuote.hs:64–119`)**: Confirmed at lines `64–70, 115–118` that `BashQuoteAuthority` retains the three resolved `Name`s (`quoter`, `command`, `pack`) and the evaluated `[(ModIface, Maybe CanonicalInterfaceAdmission)]` list (`bqaRetainedInterfaces`).

2. **`R6-02` — `PriorNativeProductReference::Home` Version & Shared Membership Primitive ([Task 1.4](../../epic-1-compiler-inventory/task-1.4-rust-prior-product-lookup/TASK.md))**:
   - Confirmed at `certified_products.rs:6497–6505`: `target_prior_produced_group` calls `self.prior_program_product(&product.owner().unit, &product.owner().module, Some(&product.owner().module_version), Some(PriorNativeProductReference::Home { ordinal: key.original_ordinal }))`. Including `version: Option<&'a ModuleVersion>` inside `PriorNativeProductReference::Home` is required so removing the outer positional parameters does not drop the producer's `module_version` constraint.
   - Sharing the exact group/binder membership primitive while keeping the five callers' surrounding workflow checks (`current_source_child` `NewProduct`/bound-artifact checks at `5289–5330`, `available_source_dependency` `Unavailable` handling at `5095–5134`, and nominal metadata authentication at `9153–9172`) and `InventoryOperation` budget charging (`declaration_context.rs:1314–1350`) distinct is accepted.

3. **`R6-03` — Captured Detached Scope, Fallible Lease Acceptance, and Non-Optional Workbench ([Task 2.1](../../epic-2-private-execution-lifecycle/task-2.1-runtime-checked-return/TASK.md), [Task 2.2](../../epic-2-private-execution-lifecycle/task-2.2-actor-execution-authority/TASK.md), [Task 2.3](../../epic-2-private-execution-lifecycle/task-2.3-autonomous-drop-cleanup/TASK.md))**:
   - **`CapturedCheckpointScope` (`resident_workbench.rs:13686–13695`)**: Confirmed that `scope` and `retained` in `capture_retained_context_scope` both refer to the newly minted detached snapshot (`let scope = session.mint_detached_scope(...)?; session.retain_lexical_scope(scope)`). Storing `{ retained_disposal, retained_capsule }` and deriving `captured_scope()` from `retained_capsule` eliminates any possibility of mismatch.
   - **`HostInputRetirement::keep_binding` (`resident_workbench.rs:5440–5450`)**: Confirmed that `keep_binding` must call `lease.lock().accept()?` before disarming `HostInputCustody::Private`; taking/dropping an unaccepted `PrivateHostBindingLease` queues abandonment (`resident.rs:2435–2455`).
   - **`OwnedExecution.workbench` (`owned_workbench.rs:1170–1173`) and `ReadyBlockObservation` (`resident_workbench.rs:17190–17209`)**: Confirmed that `owned.workbench.take()` existed only for the consuming `.with_private_execution(private.clone())` transition being removed by `2.2`, and `ReadyBlockObservation` has a non-optional `CheckedExpressionLift`. Leaving `WorkbenchAfterToolExecution`'s internal state machine out of this hygiene pass while keeping the supersession skip is agreed.

---

## 2. Response to `R6-04` Question — Concrete Rule Table for [Task 3.4](../../epic-3-verification-and-qualification/task-3.4-migration-contract-checks/TASK.md) (`Agreed`)

Replacing the broad syntax/arity lint with the bounded [Task 3.4](../../epic-3-verification-and-qualification/task-3.4-migration-contract-checks/TASK.md) (`scripts/check-g3-contracts.py`, `//scripts:g3_contract_check`) is accepted. Answering Astra's question (`round-6-type-contract-review.md:163–166`):

> *"Do you see a specific ownership property it misses that should be enforced by a compiler/API check or discriminating history? Please name that property and consumer rather than expanding the syntax blacklist."*

No additional syntax class is needed. To make `scripts/check-g3-contracts.py` concrete and zero-ambiguity for the implementer, [Task 3.4](../../epic-3-verification-and-qualification/task-3.4-migration-contract-checks/TASK.md) now enumerates the exact 4 rule groups from the Epic 1 and Epic 2 deletion manifests:

| Rule ID | Owning Task | Checked Files | Enforced Ownership / Deletion Invariant |
|---|---|---|---|
| `G3-C01` | 1.1, 1.2 | `bridge/haskell/src/Tidepool/*.hs`, `bridge/haskell/execution-schema/Tidepool/*.hs` | Forbidden legacy standing/projection identifiers (`CurrentOriginalInventory`, `currentOriginalBindingsExcept`, `keepPreparedTop`, `skippedFromRecovery`, `pprOriginalReferences`, `ownedPprOriginalReferences`, `pprOriginalBindings`, `ownedPprOriginalBindings`, `actualOriginalNamesRef`, `actualOriginalReferencesRef`, `completionExternalOriginals`, `completionExternalOriginalBindings`, `targetOriginalReferences`) and replaced coordinate/witness definitions (`type NativeGroupKey = (`, `type PriorHomeGroup = (`, `type GlobalWitnessFor reference = (`, `type PackageWitness = (`, `CertifiedPackageEvidence !Text !Text !Text`, `PackageOwner T.Text T.Text T.Text`). |
| `G3-C02` | 1.1 | `bridge/haskell/src/Tidepool/StageNativeInventory.hs`, `bridge/haskell/execution-schema/Tidepool/ExecutionSchema.hs` | Layering boundary: `StageNativeInventory.hs` must not import `Tidepool.ExecutionProjection`, `Tidepool.PreparedRecovery`, `Tidepool.GhcPipeline`, `Tidepool.CertifiedProducts`, or `Tidepool.CompilerProducts`; `ExecutionSchema.hs` must not import `Tidepool.ExactScope`. |
| `G3-C03` | 1.4 | `tidepool/toolchain/src/certified_products.rs`, `tidepool/toolchain/src/declaration_context.rs` | Single prior-product lookup and whole-query construction: no `prior_nominal_member`, `prior_program_product(`, `prior_nominal_product`, `receipt_source_member(`, `Option<PriorNativeProductReference` (or qualified equivalent), or `ReceiptImportOwner::Source { .. }` wildcard field dropping. |
| `G3-C04` | 2.1, 2.2, 2.3 | `tidepool/runtime/src/session/*.rs`, `exomonad/actor/src/**/*.rs` | Single return/lifecycle authority: no `resume_superseded_classified`, `resume_superseded_value`, `accept_retired_return`, `restore_lexical_scope`, `OwnerStamp::capture`, `publication_empty`, `owned.private`, `workbench: Option<ResidentWorkbench>`, or cell-terminal `ParkedHoleAbortGuard` on `OwnedExecution`. |
