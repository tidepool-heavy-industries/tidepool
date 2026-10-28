# Epic 1 — Compiler provenance and target selection

Status: foundations joined; target-demand and remaining consumer migrations active.
The sealed input/backing foundation is joined at `4ef241d103`. Target-selection
candidate `2562391714` has bounded independent acceptance and local execution,
but is not yet joined. The [live ledger](../wave-1-checkpoint.md) owns evidence;
this epic remains incomplete through deletion and full matrix qualification.
Parent: [overall plan](../README.md). See [parcel waves](../execution-waves.md).
Latest accepted design: [Argon round-6 cross-check](../reviews/argon/round-6-crosscheck.md)
confirms the three-phase architecture, correct payloads, bounded nominal types
and whole Rust queries. Task 1.1 owns the neutral row and upper backing issuer;
there is no lower-to-upper import. The
[correctness enforcement extension](../reviews/astra/round-7-correctness-enforcement.md)
adds constructor/export audits, derived-index laws, refused-seal and recovery-round
contracts, and maintained generated next-consumer histories in Task 3.1.1.
Task 1.4 retains current-selection refusal and exact historical selection.
Current owning task release gates govern implementation.

The Round-6 refinements are corrected by [Astra's source review](../reviews/astra/round-6-type-contract-review.md).
The current tasks preserve actual payload/transition semantics and bound the
migration. Broad tuple/conversion bans and invented source types are not gates.

## Contract and source boundary

One admission owner decides native provenance. Two projection scopes derive
different emission choices from it. Neither demand nor certification reconstructs
standing from whichever map happens to contain a symbol first.

| Owning files at c07fc9f467 | Role |
|---|---|
| OriginalProductRoots.hs:145–245 | Group demand traversal; move shared neutral types below this consumer |
| ExecutionProjection.hs:338–363, 987–1122, 1882–1885, 3158–3185 | HOME product lowering, target lowering, top retention, nullary references |
| GhcPipeline.hs:427–437, 481–494, 6408–6449, 6989–7007, 7238–7300 | Input admission, HPT Name resolution, duplicate census, source reachability |
| CompilerProducts.hs:707–806, 959–1088 | Current inventory and stage HOME recovery |
| CompilerRequest.hs:769–915, 1247–1292, 1455–1518 | Per-target demand, repeated stages, declaration roots |
| CertifiedProducts.hs:288–298, 417–496, 889–934, 1138–1160 | Witness encoding and independent closure checks |
| tidepool/toolchain/src/certified_products.rs:5072–5112, 5249–5297, 5815–5854 | Exact prior receipt consumers |

Haskell paths in this table are under `bridge/haskell/src/Tidepool/`.
Read-only upstream contracts: ExactScope's admitted WorldOriginalReference
(3640–3656), native group observations, canonical interface evidence, finalized
module products, and Rust authenticated demand. Preserve their authority.

## Module dependency and phase design

New `Tidepool.StageNativeInventory` sits below OriginalProductRoots and
ExecutionProjection, importing only existing lower schema/provenance modules.
It must not import ExecutionProjection, PreparedRecovery, GhcPipeline,
CertifiedProducts or CompilerProducts. Relocate neutral aliases such as
PriorHomeGroup downward if needed; reexports are not competing implementations.
Cabal/generated source registration must follow the existing generator.

1. **StageNativeInputBasis**, constructed before HOME recovery: selected module
   provenance and actual GHC Names resolved from authenticated inputs. Provenance
   distinguishes fresh source, recoverable canonical HOME, exact input, candidate,
   prior-stage HOME and external World Original. Retained generations and package
   evidence remain explicitly admitted symbol evidence. Canonical observations
   remain available separately from body-recovery eligibility.
2. **StageNativeInventory**, sealed after HOME recovery and product admission:
   exact group facts for current/prior/candidate/exact HOME; module/symbol
   references for external World Originals. Rust retains their hidden graph.
   Existing prepared-code/artifact payloads refer to these issued facts without
   another classifier. Historical custody is indexed by exact coordinates;
   selected symbol standing is a derived view, not a globally unique name map.
   Ordered typed edges retain historical coordinates, generations, Original
   references and direct-package order. Emitted groups have local payload backing;
   borrowed exact/prior/candidate groups retain their authenticated backing owner.
   No universal local-payload bijection or lossy symbol-set graph is permitted.
3. **TargetNativeSelection**: derives local groups, imported HOME groups,
   retained values and external World uses. It selects explicit entry/auxiliary
   or declaration-export roots, projects the target, authenticates actual external
   demand, and carries that demand with the same final target through certification.

Two recoveries remain distinct: stage HOME body recovery populates the inventory;
target wire-program recovery incorporates package code into a projection. New
target recovery invalidates that projection and recomputes its selection. It
does not revise an external World module into current HOME.

Two scopes remain distinct: HomeModuleProjectionScope uses the input basis;
TargetProjectionScope uses sealed groups and output roots. Whole recursive
groups containing entry/auxiliary roots stay local in the target.

## Tasks, ownership and order

- [1.1](task-1.1-inventory-and-projection/TASK.md): leaf contract and both scopes.
- [1.2](task-1.2-pipeline-and-certification/TASK.md): migrate all production classifiers.
- [1.3](task-1.3-bash-quasiquote-closure/TASK.md): authenticated producer and consumer closure.
- [1.4](task-1.4-rust-prior-product-lookup/TASK.md): one exact lookup/result.

1.1 must settle its interface with 1.2 before parallel implementation. Their
first integrated compile is an early gate; a new leaf with unmigrated consumers
is incomplete. 1.3 shares GhcPipeline with 1.2: assign functions or serialize.
1.4 may be independent after its return contract is agreed. Task 3.1 owns the
compositional oracle and checks each result through the next real consumer.

## Deletion manifest

Remove CurrentOriginalInventory and its actual currentOriginal* fields,
pprOriginalReferences/ownedPprOriginalReferences, the freezeSiblings RHS census
as a standing issuer, completionExternalOriginals/Bindings, independent
currentOriginalBindingsExcept and keepPreparedTop policy, and the separate
targetOriginalReferences map/fallbacks. Remove branch-local OriginalBindingSelection
if introduced. Remove prior_nominal_member and prior_program_product from Rust.
No old route may survive behind cfg(test), an adapter or a fallback predicate.

Retain canonical observation and prepared-site sibling resolution. Retain artifact
storage and independent observed group-witness checks. Derived indexes need
documented derivation, immutable inputs and no mutation/classification API.

## Acceptance and review

Run task-local commands, then [matrix 3.1](../epic-3-verification-and-qualification/task-3.1-fast-compiler-matrix/TASK.md).
The epic owner inspects EqValue's actual current/prior reference and recovered
module origin before asserting the proposed dynamic root cause. Challenge missing
authority, same-name historical alternatives, mixed SCCs and declaration roots.
Final stage/item exact-use equality and Rust native-group subset checks remain.

Acceptance requires joined compilation, nonzero matrix execution, a sensitivity
control, no surviving independent classifiers, and an independent adversarial
review of the exact integrated SHA. No hosted qualification starts from this
epic's component pass alone.

