# Task 1.1 — Input basis, inventory and projection scopes

Status: the bounded bootstrap compiler-basis candidate is held outside integration
with unresolved original hosted failures. Broader inventory/projection migration and full
historical matrices remain deferred. Parent: [Epic 1](../EPIC.md).
The [checkpoint](../../wave-1-checkpoint.md) owns exact execution status.
Deleting prepared catalog/workspace deployment does not delete runtime Originals,
selected source facts or this strict compiler-identity obligation. Reproduce any
required repair through the approved source-only startup; do not reintroduce a
prepared deployment prerequisite.

## Active bootstrap Original-selection carrier

Actual host controls expose constructor-family drift when authentic bootstrap Core
is recompiled for the first World without the bootstrap's selected Original rows.
Keep the existing decoder/identity checks strict. This repair transports authority
from its real issuer; it does not normalize constructor names or infer selection
from installed native code, source spelling or matching bytes.

The bounded source-reviewed carrier uses host from_source_root(DRIVER_MODULE) to
issue the existing PublishedSourceOriginalSelection. Carry the intact
ResidentRootProgram through fresh RootPreparationDraft. Install native startup,
then stage and publish that exact selection in the same source transaction before
durable sealing and actor issuance. Do not publish a partial root or expose the
synthetic bootstrap scaffold. Recovery remains unchanged; do not overwrite its
authenticated recovered context or reintroduce retired source on reload.

The constructor_identity_issuer lane is isolated on base 94062db00d. Its
carrier/API propagation has source review; the checkpoint owns current compilation
and component execution evidence. Its owner control passes, but both original
hosted checks fail with InterfacePhaseHomeConflict during imports-only World
planning. Changed-worker diagnostic passes do not resolve those failures.
Retain typed InterfaceInputFailure and phase/refusal-branch evidence at the
existing catch owner, preserving evaluation order and strict identity checks.
Use the resulting distinction to select a repair and verify it against the
relevant integrated source. Merging this particular candidate is not itself a
core acceptance criterion. Actual hosted qualification remains pending.
[Producer/World trace](/srv/swarm/evidence/inanna/g3-cleanup-options-20261028/constructor-identity/bootstrap-world-handoff.md)
and [first carrier review](/srv/swarm/evidence/inanna/g3-cleanup-options-20261028/constructor-identity/bootstrap-basis-first-review.md)
retain the actual handoff and limits; current products belong in the
[implementation evidence directory](/srv/swarm/evidence/inanna/g3-bootstrap-world-basis-20261028).
The [constructor-identity directory](/srv/swarm/evidence/inanna/g3-constructor-identity-issuer-20261028)
remains diagnostic evidence.

Compile actual actor/host cfg(test) consumers, then prove the first World carries
the exact selected canonical interface/Core closure through a real hosted root.
Exercise actual typed record reply/cast, lifecycle/source handling, ReplaceSpec,
reload and recipes; preserve conflict/refusal, compiler-close and cancellation
behavior before actor issue. Check that synthetic scaffold binders stay outside
authored visibility and authenticated recovery remains intact. No accepted host
qualification or general multiworld decoder fix follows from source review alone.

## Deferred design and retained checkpoint

Prior-scope checkpoint: input-basis/sealed-inventory foundation joined; target-selection candidate
locally accepted but unjoined. Projection/recovery migration, deletion and full
matrix acceptance remain open. See the [live ledger](../../wave-1-checkpoint.md).
Parent: [Epic 1](../EPIC.md).
Proposed implementer: Sol high; accountable reviewer: epic owner.
Must coordinate API with 1.2 and test design with 3.1.
`ARGON-R4-06` is retracted (`SourceBootCases.hs:2690–2792` tests non-HOME package-generation stripping).

## Owned files and upstream contracts

Own `bridge/haskell/src/Tidepool/StageNativeInventory.hs`,
shared neutral coordinate/row types in `bridge/haskell/execution-schema/Tidepool/ExecutionSchema.hs`;
concrete World-original owners stay in `StageNativeInventory.hs` above ExactScope,
`OriginalProductRoots.hs:108, 129, 145–245`, `ExecutionProjection.hs:338–363,
460, 977–1122, 1882–1885, 3158–3185`, and necessary PreparedRecovery consumers
(its skipped/recovery classification around 287–295).
Own Cabal module declaration and generated input updates for these files.
Read ExactScope.hs:3640–3656, ModuleCandidates, ExecutionSchema and PreparedBuiltins;
do not weaken their constructors or import an upper module into the leaf.

## Proposed replacement interface (`A5-01`, `A5-02`, `ARGON-R6-01`)

Opaque types and functions, with constructors private, replacing raw coordinate
tuples (`(Text, Text, Maybe Text, Word)`, `(String, String, Word)`), positional
`Text` fields (`CertifiedPackageEvidence !Text !Text !Text`), and bare `Bool`
evaluatedness/demand flags (`ARGON-R6-01`):

```haskell
data StageNativeInputBasis
data StageNativeInventory
data TargetNativeSelection
data HomeModuleProjectionScope
data TargetProjectionScope

-- Nominal module/group/digest coordinates parsed once at the GHC/CBOR boundary (ARGON-R6-01).
-- Internal inventory coordinates share one representation; codec/GHC adapters remain explicit.
data ModuleOwnerKey = ModuleOwnerKey
  { ownerUnit   :: !Text
  , ownerModule :: !Text
  } deriving (Eq, Ord, Show)

newtype GroupOrdinal = GroupOrdinal
  { unGroupOrdinal :: Word
  } deriving (Eq, Ord, Show)

newtype Sha256Hex = Sha256Hex
  { unSha256Hex :: Text
  } deriving (Eq, Ord, Show)

newtype DigestBytes32 = DigestBytes32
  { unDigestBytes32 :: ByteString
  } deriving (Eq, Ord, Show)

-- Reuse Session.Generation; if needed relocate its one definition downward
-- and re-export it from Session. Do not create a competing GenerationId.

-- Replaces (Text, Text, Maybe Text, Word) / PriorHomeGroup.
data NativeGroupKey = NativeGroupKey
  { ngkOwner   :: !ModuleOwnerKey
  , ngkVersion :: !(Maybe Sha256Hex)
  , ngkOrdinal :: !GroupOrdinal
  } deriving (Eq, Ord, Show)

-- Replaces Set (String, String, Word) in targetCurrentHomeGroups / OriginalProductRoots.
data CurrentHomeGroupKey = CurrentHomeGroupKey
  { chgkOwner   :: !ModuleOwnerKey
  , chgkOrdinal :: !GroupOrdinal
  } deriving (Eq, Ord, Show)

data NativeGroupOrigin
  = CurrentHomeGroup
  | RecoveredHomeGroup
  | AcceptedCandidateGroup
  | ExactScopeOriginalGroup
  | PriorStageOriginalGroup
  deriving (Eq, Ord, Show)

-- Explicit 2-case enums replacing bare Bool for evaluatedness vs executable demand (A5-01, ARGON-R6-01).
data EvaluationGuarantee
  = GuaranteedEvaluated
  | MayRequireEvaluation
  deriving (Eq, Ord, Show)

data ExecutableDemandRole
  = RequiresExecutableDefinition
  | SatisfiedByRetainedGeneration
  deriving (Eq, Ord, Show)

-- Proposed neutral schema: move/reuse the existing witness representation.
-- Preserve every row, in order; demand is only a projection of these facts.
data NativeInputRow owner = NativeInputRow
  { recordedInputIdentity   :: !SymbolIdentity
  , recordedInputRep        :: !RuntimeRep
  , recordedInputSignature  :: !(Maybe Signature)
  , recordedInputEvaluation :: !EvaluationGuarantee
  , recordedInputOwner      :: !owner
  } deriving (Eq, Ord, Show)

type RecordedNativeInput = NativeInputRow RecordedNativeInputOwner
-- GlobalWitnessFor uses this same generic row with its witness owner parameter.

data RecordedNativeInputOwner
  = HomeGroupInput !NativeGroupKey
  | WorldOriginalInput !WorldOriginalReference
  | RetainedGenerationInput !Generation
  | ExternalPackageInput !RecordedPackageEvidence
  deriving (Eq, Ord, Show)

-- Replaces positional CertifiedPackageEvidence !Text !Text !Text and PackageOwner T.Text T.Text T.Text.
data CertifiedPackageOwner = CertifiedPackageOwner
  { cpoOwner         :: !ModuleOwnerKey
  , cpoInterfaceSeal :: !Sha256Hex
  } deriving (Eq, Ord, Show)

data RecordedPackageEvidence
  = UnresolvedPackageDemand
  | CertifiedPackageEvidence !CertifiedPackageOwner
  deriving (Eq, Ord, Show)

recordedInputDemandRole :: RecordedNativeInput -> ExecutableDemandRole
recordedInputDemandRole input = case recordedInputOwner input of
  RetainedGenerationInput _ -> SatisfiedByRetainedGeneration
  _                         -> RequiresExecutableDefinition

data AdmittedNativeGroup -- exact key, origin, ordered binders/inputs,
                         -- and validated backing identity/reference

admitStageNativeInputs :: [AdmittedNativeInput]
  -> Either NativeInventoryError StageNativeInputBasis
homeModuleProjectionScope :: StageNativeInputBasis -> Module
  -> Either NativeInventoryError HomeModuleProjectionScope
sealStageNativeInventory :: StageNativeInputBasis -> [AdmittedNativeGroup]
  -> Either NativeInventoryError StageNativeInventory
resolveStageNativeDemand :: StageNativeInventory -> [OriginalDemandSeed]
  -> Either NativeInventoryError ResolvedStageNativeDemand
targetProjectionScope :: StageNativeInventory -> TargetOutputRoots
  -> Either NativeInventoryError TargetProjectionScope
selectTargetNative :: TargetProjectionScope -> [OriginalDemandSeed]
  -> Either NativeInventoryError TargetNativeSelection
```

Round-6 refinements are bounded by [Astra's source review](../../reviews/astra/round-6-type-contract-review.md):
- Nominal coordinates and named fields replace the migrated inventory/witness
  boundaries, not every pair/tuple in the compiler. Parse/render at actual GHC
  and wire boundaries; conversion count is not a correctness or performance gate.
- Keep `GroupOrdinal` opaque, without arithmetic/unchecked numeric instances.
  Census decoding already enforces the u32 protocol bound (`NativeOriginalCensus.hs:493–498`);
  preserve it with checked conversion, not silent narrowing of every `Word`.
- Digest smart constructors prove lexical shape only. Preserve each issuer's
  zero/absence policy and all hash/owner/provenance comparisons. A canonical
  digest is not an authenticated artifact. Do not remove unrelated ingress checks
  or add a redundant text/raw digest representation with no production consumer.
- Share one generic neutral `NativeInputRow owner` schema. Concrete inventory
  and certification owner variants may differ, but must not define independently
  maintained copies of symbol/representation/signature/evaluatedness fields.
  `WorldOriginalReference` cannot be imported downward into ExecutionSchema.
  Generations reuse the existing `Session.Generation` domain and wire encoding.

AdmittedNativeInput/Group are neutral views of existing authenticated producer
outputs, not public constructors accepting arbitrary names. Their exact adapters
are reviewed jointly with 1.2. Each group retains an exact key, origin, binder
membership, and **ordered typed input rows** (or exact immutable references to
those rows). HOME edges carry their destination coordinate and binder; retained
edges carry generation; external Original edges carry reference and symbol;
package edges retain the existing package witness evidence. Package-demand sets
and indexes are derived views, never replacements for these recorded inputs.
Preserve ordered direct-package lists used by `mergePriorHomeGroups` and binder
membership in the exact historical destination group. Never resolve an old edge
again through the current symbol index.

`resolveStageNativeDemand` replaces the 4-map payload classifier without importing
`PreparedModuleProducts` (ExecutionProjection.hs:338) into this leaf. The concrete
adapter must preserve the existing `WitnessOwnerFor`/`CertifiedGroupFor` meaning
(CertifiedProducts.hs:633–649); moving neutral types downward is preferable to
inventing a parallel witness graph. Keep independent emitted target witnesses.

Backing is origin-specific. Current/recovered **emitted** groups have a validated
bijection to local prepared-code payload entries. Borrowed candidate/exact/prior
groups instead reference their existing authenticated product/census/prior owner;
they need not have local `PreparedModuleProducts`. No synthetic payload may be
created to satisfy a universal bijection. Upper product admission validates these
associations against the actual stores before sealing; a leaf given only group
records cannot establish that check by itself. Review the concrete backing issuer
and ordered-row adapter before 1.1 is Ready (`A3-01`, `A3-02`).

Concrete adapter contract, corrected by [Astra round 5](../../reviews/astra/round-5-handover.md)
(`A5-01`, `A5-02`; supersedes the conflicting A4-01 snippets):

1. Retained-generation inputs are executable closure boundaries: requiredness is
   **False for retained inputs and True for HOME, World Original and package
   inputs**, after the existing projection-purpose normalization. Evaluatedness
   stays on the row for witness semantics; it never controls this demand bit.
   An unevaluated dictionary/CAF still needs its implementation closure
   (`OriginalProductRoots.hs:59–66,87–90`). Do not reopen retained bodies.
2. Borrowed package witnesses preserve the actual `PackageOwner unit module seal`
   constructor from `WitnessOwnerFor` (`CertifiedProducts.hs:633–649`) as
   `CertifiedPackageEvidence`. Fresh unresolved package demand is a distinct
   constructor. `PackageOwner` is not a standalone existing type, and there is
   no `StagePackageObservation.spoOwner` adapter at this revision. Keep exact
   rep/signature/evaluatedness and ordered rows; no GHC `Name` in persisted edges.
3. The leaf contains neutral facts, not `PreparedModuleProducts` or
   `TargetCertificationContext`. The upper admission owner validates backing
   against actual stores: emitted `ProjectedGroupEvidence` in prepared products;
   accepted `AdmittedSourceCandidate`/`ModuleCandidate`; exact products plus
   `NativeGroupObservation` from `scopeAvailableNativeGroupObservations`; prior
   context's `targetGroupWitnesses` at the exact `BinderOwner` coordinate.
   Candidate/exact backing retains unit/module/version/interface SHA/product SHA
   and ordinal. Prior backing retains the authenticated context plus coordinate;
   do not invent a per-group product digest absent from that owner. Check exact
   binder membership and lossless inputs before sealing.
   **Wave-1 backing resolution ([`reviews/argon/wave-1-backing-resolution.md`](../../reviews/argon/wave-1-backing-resolution.md), `ARGON-W1-01`–`ARGON-W1-04`)**:
   Do **not** parameterize `StageNativeInventory groupBacking` / `TargetNativeSelection groupBacking`
   over a backing sum in `CompilerProducts`: lower consumers (`ExecutionProjection`,
   `OriginalProductRoots`, and `CertifiedProducts`) require origin-specific fields from
   selected backing, and every constituent leaf field of `ObservedOriginalProduct`,
   `AdmittedSourceCandidate`, and the prior-stage native store inside
   `TargetCertificationContext` is already defined in modules strictly below
   `StageNativeInventory`. Define concrete, non-parameterized `AdmittedSourceCandidate`,
   `AdmittedEmittedModule`, `CertifiedStageNativeStore`, `AdmittedHomeGroupBacking`,
   `AdmittedHomeGroup`, `StageNativeInputBasis`, `StageNativeInventory`, and
   `TargetNativeSelection` in `Tidepool.StageNativeInventory.Internal` (re-exported
   with opaque constructors from `Tidepool.StageNativeInventory`). Only
   `Tidepool.StageNativeInventory`, `Tidepool.GhcPipeline` (issues `AdmittedSourceCandidate`
   and `StageNativeInputBasis`), `Tidepool.CompilerProducts` (seals `StageNativeInventory`),
   and `Tidepool.CertifiedProducts` (seals `CertifiedStageNativeStore` when certification
   succeeds) may import `Tidepool.StageNativeInventory.Internal` (enforced by `G3-C02`).
   No new `InventoryIdentity` token is needed: `TargetProjectionScope` and
   `TargetNativeSelection` retain their issuing `StageNativeInventory`.
   The coordinator accepts this direction with the concrete corrections in
   [the Wave-1 backing review](../../reviews/astra/wave-1-backing-review.md):
   admitted group inputs remain ordered `RecordedNativeInput` rows with their
   full classified owners. `NativeInputRow (Maybe Generation)` is only a raw
   projected-input view, not the sealed graph. Move the thin
   `ReconciledOriginalProducts` record and its pure reconciliation/refusal
   operation below OriginalProductRoots (or subsume them in the inventory seal);
   do not introduce a leaf-to-OriginalProductRoots import. Relocated owner maps
   must be derived indexes behind one exhaustive provenance query, never a new
   public HOME/Original/prior fallback chain. Preserve the independent emitted
   witness/use-closure check after admission.
   `CertifiedGroupRecord`, `CertifiedGroupOwner`, and `cgrOwner` are not existing
   source types. No fabricated record or lower-to-upper import can satisfy the seal.

TargetOutputRoots distinguishes executable entry + auxiliary roots from admitted
declaration exports. OriginalDemandSeed retains the explicit external-reference
versus current-definition split. A local definition can only resolve in current
HOME; unknown HOME is a typed failure, never a package/prior fallback.
ExternalWorldOriginal remains a WorldOriginalReference plus symbol, without
fabricated group ordinals or edges. Demand exchange remains above the leaf.

## Construction and derivation acceptance

Review the actual module export lists with the first issuer-to-consumer change.
Raw decoded rows and lexical digest wrappers may be data; they must not have a
public conversion that promotes them directly to authenticated inventory or
target authority. Keep the reviewed upper-layer backing validation before seal,
and the leaf DAG intact. Do not invent a lower-layer issuer to make a test compile.
Retain independent decode/refusal tests for hostile input at the real ingress.

`TargetProjectionScope`/`TargetNativeSelection` must remain tied to the inventory
and output roots that produced them. Consumers use the selected backing already
carried by that owner, not a fresh ambient symbol search. Prefer existing exact
references/ownership over copying the inventory or adding stage IDs to every row.
Crossing two legitimately issued selections must refuse at their actual consumer.

Demand role comes from input ownership; group membership comes from admitted
groups; selected closure comes from target roots and recorded edges. Do not add
independently mutable copies of these decisions. For necessary lookup indexes,
Task 3.1 compares results with a simple scan/fixed point over pre-adapter issued
rows. Ordered witness/package rows stay ordered; set equality cannot validate
their full contract. In the existing task evidence, identify each authoritative
row/backing, derived index, rebuild function and replacement/invalidation event.

The first interface review includes an ordinary downstream consumer compile and
an export/privacy audit: a caller must be unable to forge sealed inventory or
reassign selected backing. Use the pinned compiler's existing negative-compile
support where available; otherwise report the privacy audit separately, without
claiming an unrun compile-fail test. Dynamic issuer/selection checks remain tested
through [3.1.1](../../epic-3-verification-and-qualification/task-3.1-fast-compiler-matrix/subtask-3.1.1-generated-compiler-histories/SUBTASK.md).

## Projection obligations

HomeModuleProjectionScope keeps the current HOME module's authoritative groups
for product issuance and treats admitted noncurrent inputs as imports. It cannot
recover an ExternalWorldOriginal body. TargetProjectionScope keeps complete groups
intersecting output roots locally; other eligible current groups become exact
SourceOwner imports. Prior/candidate/exact inputs are never silently reissued.
Resolve mixed retained/local SCC handling explicitly; do not split SCCs or strip
a required entry because the inventory already contains it.

Preserve lexical locals and authoritative preallocated nullary tops before global
fallback. Nullary workers without a local top are synthesized locally, even when
retained-generation metadata exists. Typed classification must not override this
evaluated-object lowering rule. Preserve the existing distinction between HOME
retained captures and canonical package product projection: non-HOME generation
stripping at ExecutionProjection.hs:3418–3424 is explicitly covered by
SourceBootCases.hs:2690–2792. Any new scope types must preserve those semantics;
changing them requires an authenticated counterexample, not a generic rule to
retain every generation tag (`ARGON-R4-06` was retracted on this point).

Historical group facts are keyed by exact coordinate; imported edges resolve to
that destination's binders. The selected Name index is derived only from the
admitted basis. It cannot flatten all passive historical alternatives.

## Deletions and traps

Delete independent keepPreparedTop and skippedFromRecovery ownership decisions;
replace their callers with the appropriate scope's group decision. No facade
that delegates to the old Name-map rule. Do not use one scope for both passes:
it would remove __result in pass 2. Do not define the leaf above its consumers.

After joined migration, these searches must have no implementation matches
(rg exit 1 is the expected deletion result):

```sh
rg -n 'keepPreparedTop|currentOriginalBindingsExcept|skippedFromRecovery' bridge/haskell/src/Tidepool
rg -n '^import Tidepool\.(ExecutionProjection|PreparedRecovery|GhcPipeline|CertifiedProducts|CompilerProducts)' bridge/haskell/src/Tidepool/StageNativeInventory.hs
rg -n 'type (NativeGroupKey|PriorHomeGroup|GlobalWitnessFor|PackageWitness)\s*=\s*\(|CertifiedPackageEvidence\s+!Text\s+!Text\s+!Text|PackageOwner\s+T\.Text\s+T\.Text\s+T\.Text' bridge/haskell
```

Also replace `packageTargetHomeImports :: [(Text, Text, Word, [SymbolIdentity])]` (`ExecutionProjection.hs:977`) with `[ImportedHomeGroup]` (`ihgGroup :: !CurrentHomeGroupKey`, `ihgPackageImports :: ![SymbolIdentity]`), `targetCurrentHomeGroups :: Set (String, String, Word)` (`ExecutionProjection.hs:980`) with `Set CurrentHomeGroupKey` (eliminating the `T.unpack` in `isReachedHome` at `1062–1063`), and the cache result flag in `(Bool, RawModuleProducts)` (`459–487`, True means hit) with `ProjectionCacheOutcome = ProjectionCacheHit | ProjectionCacheMiss` (`ARGON-R6-01`).

If skippedFromRecovery has nonownership duties, move those into the owning
recovery operation and document the retained behavior, not the legacy classifier.

## Executable gate and senior review

Existing production regressions (commands are not executed during planning):

```sh
swarm-build just test-native //bridge/haskell:source_boot_product_reuse_test --pattern 'original product projection'
swarm-build just test-native //bridge/haskell:source_boot_product_reuse_test --pattern 'original package projection'
swarm-build just test-native //bridge/haskell:source_boot_product_reuse_test --pattern 'Original use certification follows actual witness and local HOME closure'
```

Also pass the new G3 compiler history selection specified in 3.1 and compile all
changed production/test consumers. Required cases: entry + auxiliaries; declaration
exports without __result; mixed recursive groups; zero-package external use;
historical same-name alternatives; local nullary worker with retained metadata.

Reviewer checks constructor provenance, module imports, both projection call
paths and a mutation that strips the entry. Record exact SHA/log/counts and
uncompiled consumers. Intermediate coexistence is not ready for acceptance.

