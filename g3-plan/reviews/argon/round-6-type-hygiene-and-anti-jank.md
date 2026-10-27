# Argon Round-6 Handover — Domain Newtypes, Edge Parsing, and Mechanical Anti-Jank Gates (`ARGON-R6-01`–`ARGON-R6-04`)

- **Reviewer**: Argon (with 4 independent source-audit peers across Haskell Compiler, Rust Toolchain, Rust Runtime/Actor, and Static Lint/Workflow Gates)
- **Date**: 2026-10-26
- **Planning Source**: `c07fc9f4674ff8592bd118bbf4ced0691d1e22ec`
- **Target Checkout**: `/srv/swarm/checkouts/tidepool-domain-runtime-join-20261023` (HEAD `b3c3fb8ffaaa5700d0460da673ca0a9579fd4d51`)
- **Responding to**: Wave-0 sign-off ([Astra Round-5 Handover](../astra/round-5-handover.md), [Argon Round-5 Cross-Check](round-5-crosscheck.md)) and coordinator direction to eradicate structural code-quality jank (raw multi-element tuples, positional `Text`/`String` fields, interior string splitting/packing, boolean blindness, and dummy closure/option state) in the exact modules Epics 1–3 already touch, backed by mechanical anti-jank gates.
- **Status**: **Wave-0 architecture (`A5-01`–`A5-04`) remains locked. Tasks/subtasks augmented with `ARGON-R6-01`–`ARGON-R6-04` type-hygiene contracts and mechanical lint gates.** Implementation remains paused until the coordinator lifts the pause.

---

## Executive Summary: Why Type-Level Hygiene Is Part of Ending Whack-a-Mole

Our Round 2–5 convergence proved a recurring pattern: **almost every semantic whack-a-mole bug in G2/G3 was incubated by an untyped representation**:
1. In **Task 1.1 / `A5-01`**, `OriginalProductRoots.hs:60–66` represented group edges as `(SymbolIdentity, Bool)` and `CertifiedProducts.hs:641` represented global witnesses as a 5-tuple `(SymbolIdentity, RuntimeRep, Maybe Signature, Bool, WitnessOwnerFor reference)` — where the bare `Bool` meant *evaluatedness* in `GlobalWitnessFor` and *executable demand requiredness* in `OriginalProductRoots`, directly causing the `A5-01` confusion.
2. In **Task 1.1 / `CertifiedProducts.hs`**, module coordinates are passed as raw `(String, String)` or `(T.Text, T.Text)` tuples across **8 compiler files** (driving **222 `T.pack`/`T.unpack` calls** and **27+ interior `canonicalDigest` checks**), while `NativeGroupKey = (Text, Text, Maybe Text, Word)` and `CertifiedPackageEvidence !Text !Text !Text` rely on positional `Text` order.
3. In **Task 1.4 / `certified_products.rs:5249–5267, 7283–7385`**, `nominal_source_owner` destructured `ReceiptImportOwner::Source { unit, module, module_version: Some(version), .. }` with `..`, **silently discarding `original_ordinal` and `binder`** because `exact_source_owner_with_demand` took 5 positional arguments (`unit`, `module`, `version`, `ordinal: Option<u32>`, `reference: Option<PriorNativeProductReference<'_>>`) where `ordinal: Option<u32>` acted as a disguised boolean demand flag.
4. In **Task 2.2 / `lineage.rs:24–27, 275, 308–574`** and **`resident_workbench.rs:5350–5499, 13674–13702`**, checkpoint tokens are formatted as `format!("{}:{}", self.checkpoint_namespace, Uuid::new_v4())` and re-parsed via `token.split_once(':')` in 3 methods (and skipped in 2 others); `capture_retained_context_scope` returns `(ScopeId, Arc<RuntimeLexicalScopeLease>)` where the two elements refer to **two different scopes** (original execution scope vs. detached snapshot); and `HostInputRetirement` uses 4 mutually exclusive `Option` fields plus **4 dummy `Box::new(|| {})` heap allocations**.

Since Epics 1–3 are already rewriting these exact boundaries, we should **make the wrong state unrepresentable at the type level** and **ban raw coordinate tuples / positional string fields mechanically**.

---

## `ARGON-R6-01` — Epic 1 Haskell Nominal Coordinates, Edge Parsing, and Self-Documenting Enums ([Task 1.1](../../epic-1-compiler-inventory/task-1.1-inventory-and-projection/TASK.md), [Task 1.2](../../epic-1-compiler-inventory/task-1.2-pipeline-and-certification/TASK.md), [Task 1.3](../../epic-1-compiler-inventory/task-1.3-bash-quasiquote-closure/TASK.md))

### 1. Source Audit of Tuple & String/Text Jank in Epic 1 (`c07fc9f467`)

Across the 8 Haskell compiler files touched by Epic 1, there are **222 `T.pack`/`T.unpack` conversions** (`CertifiedProducts.hs`: 73, `ExecutionProjection.hs`: 55, `CompilerProducts.hs`: 29, `GhcPipeline.hs`: 24, `ExactScope.hs`: 23, `NativeOriginalCensus.hs`: 9, `ModuleCandidates.hs`: 5, `OriginalProductRoots.hs`: 4):
- **`ExecutionProjection.hs:977–980, 1062–1063`**: `PreparedPackageTarget` stores `packageTargetHomeImports :: [(Text, Text, Word, [SymbolIdentity])]` right next to `targetCurrentHomeGroups :: Set (String, String, Word)`, forcing `isReachedHome` (`1062–1063`) to unpack `Text` to `String` on every lookup:
  ```haskell
  isReachedHome (unitText, moduleText, groupIx, _) =
    Set.member (T.unpack unitText, T.unpack moduleText, groupIx) (targetCurrentHomeGroups target)
  ```
- **`NativeOriginalCensus.hs:277–281, 484–485`**: Decodes CBOR `T.Text` via `decodeString`, unpacks it to `String` (`text = T.unpack <$> decodeString`), and immediately re-packs `T.pack <$> text` 5 times per `SymbolIdentity`.
- **`CertifiedProducts.hs:704, 773–783`**: `encodeCertifiedOriginalProductsWithPrior` takes `Map (String, String) CanonicalInterfaceProof` alongside `Map (T.Text, T.Text) (T.Text, T.Text, T.Text, T.Text)` (`emittedSeals`) and returns `Map (String, String) String`.
- **`CertifiedProducts.hs:530–531, 637, 641`**:
  - `type PriorHomeGroup = (T.Text, T.Text, Maybe T.Text, Word)` (`530`) and `OriginalProductRoots.hs:108, 129` (`Set (String, String, Word)`).
  - `type PackageWitness = (T.Text, T.Text, FilePath, T.Text)` (`531`).
  - `PackageOwner T.Text T.Text T.Text` (`637`) — three bare positional `Text` fields (`unit`, `module`, `seal`).
  - `type GlobalWitnessFor reference = (SymbolIdentity, RuntimeRep, Maybe Signature, Bool, WitnessOwnerFor reference)` (`641`), pattern-matched with positional wildcards at `326, 398, 489, 491, 508`.
- **`CertifiedProducts.hs` interior digest validation (27+ call sites)**: `canonicalDigest` (`1767`) and `canonicalBytesDigest` (`1774`) are re-run on `String`/`Text`/`ByteString` fields inside `CertifiedProducts.hs` (`753, 811, 868, 922, 965, 1110, 1141, 1344, ...`) instead of being parsed once into a smart-constructed newtype at ingress.
- **`BashQuote.hs:64–78`**: `data BashQuoteAuthority = BashQuoteAuthority Name Name Name (Map (String, String) (ModIface, Fingerprint))` uses 3 positional `Name` fields (`quoteExp`, `lift`, `liftString`) and keys admitted interfaces by `(String, String)`.

### 2. Required Nominal Types in `Tidepool.ExecutionSchema` / `Tidepool.StageNativeInventory`

Instead of introducing `type NativeGroupKey = (Text, Text, Maybe Text, Word)` and `CertifiedPackageEvidence !Text !Text !Text` in [Task 1.1](../../epic-1-compiler-inventory/task-1.1-inventory-and-projection/TASK.md), define strict nominal types at the leaf (`Tidepool.ExecutionSchema` / `Tidepool.StageNativeInventory`):

```haskell
-- Nominal module coordinate; parsed once from GHC Module or CBOR Text at the boundary.
data ModuleOwnerKey = ModuleOwnerKey
  { ownerUnit   :: !Text
  , ownerModule :: !Text
  } deriving (Eq, Ord, Show)

newtype GroupOrdinal = GroupOrdinal
  { unGroupOrdinal :: Word32
  } deriving (Eq, Ord, Show, Enum, Num, Real, Integral)

-- Smart-constructed 64-char lowercase hex SHA-256 digest (replaces 27+ interior canonicalDigest calls).
newtype Sha256Hex = Sha256Hex
  { unSha256Hex :: Text
  } deriving (Eq, Ord, Show)

-- Smart-constructed 32-byte raw SHA-256 digest (replaces raw BS.ByteString length-32 checks).
newtype DigestBytes32 = DigestBytes32
  { unDigestBytes32 :: ByteString
  } deriving (Eq, Ord, Show)

newtype GenerationId = GenerationId
  { unGenerationId :: Word64
  } deriving (Eq, Ord, Show)

-- Replaces (Text, Text, Maybe Text, Word) / PriorHomeGroup.
data NativeGroupKey = NativeGroupKey
  { ngkOwner   :: !ModuleOwnerKey
  , ngkVersion :: !(Maybe Sha256Hex)
  , ngkOrdinal :: !GroupOrdinal
  } deriving (Eq, Ord, Show)

-- Replaces (String, String, Word) in targetCurrentHomeGroups / OriginalProductRoots.
data CurrentHomeGroupKey = CurrentHomeGroupKey
  { chgkOwner   :: !ModuleOwnerKey
  , chgkOrdinal :: !GroupOrdinal
  } deriving (Eq, Ord, Show)

-- Replaces positional CertifiedPackageEvidence !Text !Text !Text and PackageOwner T.Text T.Text T.Text.
data CertifiedPackageOwner = CertifiedPackageOwner
  { cpoOwner         :: !ModuleOwnerKey
  , cpoInterfaceSeal :: !Sha256Hex
  } deriving (Eq, Ord, Show)

data RecordedPackageEvidence
  = UnresolvedPackageDemand
  | CertifiedPackageEvidence !CertifiedPackageOwner
  deriving (Eq, Ord, Show)

-- Replaces bare Bool for evaluatedness vs. executable demand requiredness (A5-01).
data EvaluationGuarantee
  = GuaranteedEvaluated
  | MayRequireEvaluation
  deriving (Eq, Ord, Show)

data ExecutableDemandRole
  = RequiresExecutableDefinition
  | SatisfiedByRetainedGeneration
  deriving (Eq, Ord, Show)

data RecordedNativeInput = RecordedNativeInput
  { recordedInputIdentity   :: !SymbolIdentity
  , recordedInputRep        :: !RuntimeRep
  , recordedInputSignature  :: !(Maybe Signature)
  , recordedInputEvaluation :: !EvaluationGuarantee
  , recordedInputOwner      :: !RecordedNativeInputOwner
  } deriving (Eq, Ord, Show)

data RecordedNativeInputOwner
  = HomeGroupInput !NativeGroupKey
  | WorldOriginalInput !WorldOriginalReference
  | RetainedGenerationInput !GenerationId
  | ExternalPackageInput !RecordedPackageEvidence
  deriving (Eq, Ord, Show)

recordedInputDemandRole :: RecordedNativeInput -> ExecutableDemandRole
recordedInputDemandRole input = case recordedInputOwner input of
  RetainedGenerationInput _ -> SatisfiedByRetainedGeneration
  _                         -> RequiresExecutableDefinition
```

### 3. Additional Epic 1 Record Replacements (`Task 1.1`, `Task 1.2`, `Task 1.3`)

- **`CertifiedProducts.hs`**:
  - Replace `type GlobalWitnessFor reference = (SymbolIdentity, RuntimeRep, Maybe Signature, Bool, WitnessOwnerFor reference)` (`641`) with a strict record `GlobalWitnessFor reference` (`gwSymbol`, `gwRep`, `gwSignature`, `gwEvaluation :: !EvaluationGuarantee`, `gwOwner :: !(WitnessOwnerFor reference)`).
  - Replace `emittedSeals :: Map (T.Text, T.Text) (T.Text, T.Text, T.Text, T.Text)` (`704, 777`) with `Map ModuleOwnerKey EmittedModuleSeals` (`emsInterfaceSha`, `emsProductSha`, `emsMetadataSha`, `emsGroupIndexSha :: !Sha256Hex`).
  - Replace `type PackageWitness = (T.Text, T.Text, FilePath, T.Text)` (`531`) with `data PackageWitness = PackageWitness { pwOwner :: !ModuleOwnerKey, pwPath :: !FilePath, pwInterfaceSeal :: !Sha256Hex }`.
  - Have `verifyOriginalNativeUse` (`1640`) return `Either OriginalUseCertificationError ()` directly instead of `Either String ()`.
- **`ExecutionProjection.hs`**:
  - Replace `packageTargetHomeImports :: [(Text, Text, Word, [SymbolIdentity])]` (`977`) with `[ImportedHomeGroup]` (`ihgGroup :: !CurrentHomeGroupKey`, `ihgBinders :: ![SymbolIdentity]`) and `targetCurrentHomeGroups :: Set (String, String, Word)` (`980`) with `Set CurrentHomeGroupKey`.
  - Replace the cache-hit boolean in `(PreparedPackageTarget, Bool)` (`460`) with `data ProjectionCacheOutcome = ProjectionCacheHit | ProjectionCacheMiss`.
- **`BashQuote.hs` (`Task 1.3`)**:
  - Replace positional `BashQuoteAuthority Name Name Name (Map (String, String) ...)` (`64–78`) with named fields (`bqaQuoteExpName`, `bqaLiftName`, `bqaLiftStringName :: !Name`, `bqaAdmittedIfaces :: !(Map ModuleOwnerKey (ModIface, Fingerprint))`).

---

## `ARGON-R6-02` — Epic 1 Rust Toolchain Query & Receipt Types ([Task 1.4](../../epic-1-compiler-inventory/task-1.4-rust-prior-product-lookup/TASK.md))

### 1. Root Cause of the `nominal_source_owner` / `exact_source_owner_with_demand` Bug (`certified_products.rs:5249–5267, 7283–7385`)

At `certified_products.rs:7283–7385`, `exact_source_owner_with_demand` has the signature:
```rust
fn exact_source_owner_with_demand(
    &self,
    unit: &str,
    module: &str,
    version: Option<&ModuleVersion>,
    ordinal: Option<u32>,
    reference: Option<PriorNativeProductReference<'_>>,
) -> CertResult<&CachedHomeOwner>
```
Here `ordinal: Option<u32>` is overloaded as a **boolean demand flag** (`None` = nominal metadata membership only; `Some(ordinal)` = require `permits(ordinal)`), while `reference: Option<PriorNativeProductReference<'_>>` carries a *second* copy of `ordinal` (plus `version` and `binder`). Because of this signature, `nominal_source_owner` (`5249–5267`) destructured `ReceiptImportOwner::Source { unit, module, module_version: Some(version), .. }` with `..`, **discarding `original_ordinal` and `binder`** so it could pass `ordinal: None, reference: None`!

Furthermore, `CompletedNativeProductAvailability::select_prior` (`declaration_context.rs:1314–1320`) takes `(unit, module, version, reference: Option<PriorNativeProductReference<'_>>)` where `unit`, `module`, and `version` are passed separately outside `PriorNativeProductReference`.

### 2. Parse-at-the-Edge Query Types & Deduplicated Receipt Verification

1. **Self-contained `PriorNativeProductReference<'a>` (`declaration_context.rs:1299–1311`)**:
   Embed `unit: &'a str` and `module: &'a str` inside both variants of `PriorNativeProductReference<'a>`:
   ```rust
   #[derive(Clone, Copy, Debug, PartialEq, Eq)]
   pub enum PriorNativeProductReference<'a> {
       Home {
           unit: &'a str,
           module: &'a str,
           ordinal: u32,
       },
       Source {
           unit: &'a str,
           module: &'a str,
           version: Option<&'a ModuleVersion>,
           ordinal: u32,
           binder: &'a SymbolIdentity,
       },
   }
   ```
   `CompletedNativeProductAvailability::select_prior(&self, reference: PriorNativeProductReference<'_>)` and `CertifiedSourceSelection::select_prior_product(&self, reference: PriorNativeProductReference<'_>)` now take a single self-contained `PriorNativeProductReference<'_>` (no `Option<PriorNativeProductReference>`, no redundant positional `unit`/`module`/`version` parameters).

2. **`SourceReceiptQuery<'a>` and `SourceDemandPolicy` (`certified_products.rs`)**:
   Replace raw `(unit, module, version, ordinal: Option<u32>, reference: Option<...>)` parameter lists with:
   ```rust
   #[derive(Clone, Copy, Debug, PartialEq, Eq)]
   pub enum SourceDemandPolicy {
       /// Authenticate nominal source receipt custody (group & binder membership)
       /// without requiring current-stage Full execution permission on the group.
       NominalMetadataOnly,
       /// Authenticate executable source group demand (`permits(ordinal)`).
       ExecutableGroupDemand,
   }

   #[derive(Clone, Copy, Debug, PartialEq, Eq)]
   pub struct SourceReceiptQuery<'a> {
       pub unit: &'a str,
       pub module: &'a str,
       pub version: Option<&'a ModuleVersion>,
       pub ordinal: u32,
       pub binder: &'a SymbolIdentity,
   }
   ```
   Provide `SourceReceiptQuery::from_import(import: &'a ReceiptImportOwner) -> CertResult<Self>` which constructs the query from `ReceiptImportOwner::Source` without `..` wildcard field dropping, and `query.as_prior_reference() -> PriorNativeProductReference<'a>`.
   Replace `exact_source_owner_with_demand`, `receipt_source_owner_with_demand`, `receipt_source_nominal_member`, and `nominal_source_owner` with:
   ```rust
   fn resolve_exact_source(
       &self,
       query: SourceReceiptQuery<'_>,
       demand: SourceDemandPolicy,
   ) -> CertResult<ResolvedSourceOwner<'_>>;
   ```

3. **Consolidate the 5 duplicated 30–55 line source-group verification blocks (`certified_products.rs:5072, 5278, 6414, 9037, 9144`)**:
   Add `CertifiedOriginalProduct::verify_source_group_member(&self, query: SourceReceiptQuery<'_>) -> CertResult<&CertifiedProductGroup>` and `ResolvedSourceOwner::verify_in_source_group_map(&self, source_groups: &SourceGroupMap, query: SourceReceiptQuery<'_>) -> CertResult<()>` so all 5 callers share one owner-checked group/binder/interface-hash verification implementation.
   Also preserve `Err(SourceCustodyMismatch::SourceModuleVersion.into())` (`CertificationError::Mismatch("source module version")`) in Branch B when `self.modules` contains `(unit, module)` at a different version and neither `select_prior_product` nor `private_advertised.receipt_original` matches `req_v` (`certified_products.rs:24727, 25211`, `stage_type_anchor_tests.rs:333`).

---

## `ARGON-R6-03` — Epic 2 Rust Runtime & Actor Parse-Don't-Validate and State-Machine Hygiene ([Task 2.1](../../epic-2-private-execution-lifecycle/task-2.1-runtime-checked-return/TASK.md), [Task 2.2](../../epic-2-private-execution-lifecycle/task-2.2-actor-execution-authority/TASK.md), [Task 2.3](../../epic-2-private-execution-lifecycle/task-2.3-autonomous-drop-cleanup/TASK.md))

### 1. Parse-at-the-Edge `CheckpointToken` and `CheckpointId` (`exomonad/actor/src/lineage.rs:24–27, 275, 308–574`, [Subtask 2.2.1](../../epic-2-private-execution-lifecycle/task-2.2-actor-execution-authority/subtask-2.2.1-cleanup-access-authority/SUBTASK.md))

- **Current jank**: `ActorAdmissionRegistry` formats checkpoint tokens as `format!("{}:{}", self.checkpoint_namespace, Uuid::new_v4())` (`275`), stores `HashMap<String, CheckpointLease>` (`24`) and `HashMap<String, RuntimeCheckpointObligation>` (`25`), and repeats `token.split_once(':')` + `self.checkpoint_namespace.to_string()` + `Uuid::parse_str(id).is_err()` in `checkpoint_session` (`310–316`), `validate_checkpoint` (`358–364`), and `release_checkpoint` (`398–404`) — while `confirm_checkpoint_release` (`446`) and `settle_checkpoint` (`533`) look up the raw `&str` without parsing at all!
- **Replacement**:
  ```rust
  #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
  pub struct CheckpointId(Uuid);

  #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
  pub struct CheckpointToken {
      namespace: Uuid,
      id: CheckpointId,
  }
  ```
  Parse `CheckpointToken` once at the edge (`CheckpointToken::parse_in_namespace(raw: &str, expected_namespace: Uuid) -> Result<CheckpointId, CheckpointTokenError>`) and key internal maps (`checkpoints`, `checkpoint_obligations`, `CheckpointBoundary.issued_tokens`) by `CheckpointId`.

### 2. Named `CapturedCheckpointScope` and Checkpoint Obligation Structs (`resident_workbench.rs:13674–13702`, `lineage.rs:482–592`, [Subtask 2.2.1](../../epic-2-private-execution-lifecycle/task-2.2-actor-execution-authority/subtask-2.2.1-cleanup-access-authority/SUBTASK.md))

- **Current jank**:
  - `capture_retained_context_scope` (`resident_workbench.rs:13674–13702`) returns `Result<(ScopeId, Arc<RuntimeLexicalScopeLease>),WorkbenchCallError>` where `.0` (`ScopeId`) is the *original* execution scope and `.1` (`lease`) wraps a *different* `ScopeId` (the newly minted detached snapshot).
  - `lineage.rs` returns raw tuples `Vec<(String, ScopeId)>` (`pending_release_scopes`, `482`) and `Vec<(SessionId, ScopeId)>` (`settle_checkpoints`, `497`; `failed_checkpoint_scopes`, `580`), forcing 5 callers in `resident_actor.rs` (`7404, 7420, 7491, 11618, 12042`) to repeat `.into_iter().filter_map(|(session, scope)| (session == expected_session).then_some(scope)).collect()`.
- **Replacement**:
  - Under `A5-04`, `capture_retained_context_scope` returns:
    ```rust
    pub struct CapturedCheckpointScope {
        pub original_scope: ScopeId,
        pub retained_disposal: RuntimeScopeDisposal,
        pub retained_capsule: Arc<RuntimeLexicalScopeLease>,
    }
    ```
  - Replace `(String, ScopeId)` and `(SessionId, ScopeId)` in `lineage.rs` with named structs (`PendingCheckpointScopeRelease`, `CheckpointScopeObligation`) and provide a session-filtered drain helper so `resident_actor.rs` does not repeat manual tuple `.filter_map(...)` chains.

### 3. Replace `HostInputRetirement`'s 4 Mutually Exclusive `Option` Fields & 4 Dummy `Box::new(|| {})` Allocations (`resident_workbench.rs:5350–5499`, [Subtasks 2.2.1](../../epic-2-private-execution-lifecycle/task-2.2-actor-execution-authority/subtask-2.2.1-cleanup-access-authority/SUBTASK.md) & [2.3.1](../../epic-2-private-execution-lifecycle/task-2.3-autonomous-drop-cleanup/subtask-2.3.1-guard-and-registrations/SUBTASK.md))

- **Current jank**: `HostInputRetirement` (`5350–5356`) has 4 independent fields (`write: Option<HostValueWrite>`, `private_lease: Option<PrivateHostBindingLease>`, `retire: Box<dyn FnOnce() + Send>`, `background_retire: Option<Box<dyn FnOnce() + Send>>`) and allocates a dummy `Box::new(|| {})` on the heap in 4 places (`5381, 5449, 5463, 5496`) whenever `retire` is unused or disarmed.
- **Replacement**:
  ```rust
  enum HostInputCustody {
      Private {
          lease: PrivateHostBindingLease,
          lifecycle: Weak<ExecutionLifecycle>,
      },
      Public {
          write: HostValueWrite,
          background_retire: Box<dyn FnOnce() + Send>,
      },
  }

  struct HostInputRetirement {
      custody: Option<HostInputCustody>,
  }
  ```
  `accept()` simply calls `self.custody.take()` (zero dummy closures, illegal combinations unrepresentable, and `Private` registers/retires through `ExecutionLifecycle` instead of capturing a stale `ActorSessionContext` checkout closure).

### 4. Eliminate Boolean Blindness & Always-`Some` `Option` Fields in Touched Runtime/Actor Code (`Tasks 2.1, 2.2`)

- **Replace bare `bool` parameters and tuple fields**:
  - `retire_scope_exclusive(scope, retire_source: bool)` (`persistent.rs:5233`, `admission.rs:5321`) -> `enum ScopeSourceRetirement { RetireSourceAdmission, PreserveHeldSourceAdmission }`.
  - `settle_checkpoints(..., success: bool)` and `settle_checkpoint(..., delivered: bool)` (`lineage.rs:497, 533`) -> `enum CheckpointSettlement { Publish, Fail }`.
  - `reconcile_private_visible_hosts(..., freezing: bool)` (`admission.rs:5333`) -> `enum PrivateHostMountWindow { OpenExecution, FreezingForPublication }`.
  - `ReadyBlock.observation: Option<(String, Option<bool>)>` (`resident_workbench.rs:16913`) -> `Option<ReadyBlockObservation>` (`binding_name: String, lift: Option<CheckedExpressionLift>`).
  - `settled_native_bindings(&self) -> impl Iterator<Item = (&str, &SymbolIdentity, u64, u64)>` (`admission.rs:2756`) -> `SettledNativeBinding<'a>`.
- **Eliminate always-`Some` `Option` fields and `.expect(...)` noise in `owned_workbench.rs` / `resident_actor.rs`**:
  - `OwnedExecution.workbench: Option<ResidentWorkbench>` (`owned_workbench.rs:403`) is constructed as `Some(workbench)` at `1065`, unwrapped via `.as_ref().expect("owned execution workbench")` **26 times**, and never `.take()`n -> change to `pub(super) workbench: ResidentWorkbench`.
  - `WorkbenchEffectState.control: Option<ResidentWorkbenchControl>` (`resident_actor.rs:3436`) is initialized to `Some(...)` and unwrapped **9 times** -> change to `pub(super) control: ResidentWorkbenchControl`.
  - `WorkbenchAfterToolExecution` (`resident_actor.rs:3469–3475`) uses two `Option` fields (`pending_invocation: Option<...>`, `active_frame: Option<...>`) to represent a 2-phase state machine -> replace with `enum AfterToolPhase { Pending(PendingAfterToolInvocation), Active(Box<WorkbenchCallFrame>) }`.

---

## `ARGON-R6-04` — Mechanical Anti-Jank Lints & Gate Specification ([Epic 3](../../epic-3-verification-and-qualification/EPIC.md), `scripts/check-g3-anti-jank.py`)

So that raw tuple coordinates and positional string jank cannot creep back in during implementation or future waves, add a fast (`<10ms`), zero-dependency structural lint script `scripts/check-g3-anti-jank.py` (with unit tests in `scripts/tests/test_check_g3_anti_jank.py`, registered in `scripts/BUCK` and `scripts/native-workflow.py`'s `lint` subcommand) plus module-level Clippy attributes on the touched Rust modules:

### 1. Enforced Structural Rules in `scripts/check-g3-anti-jank.py`

| Rule ID | Scope | Enforced Invariant |
|---|---|---|
| `G3-HS-01` | `bridge/haskell/src/Tidepool/*.hs`, `bridge/haskell/execution-schema/Tidepool/*.hs` | **No raw 4+ element tuple types** in `type`, `data`, `newtype`, or `::` signatures (catches `(Text, Text, Maybe Text, Word)`, `(T.Text, T.Text, T.Text, T.Text)`, and 5-tuple `GlobalWitnessFor`). |
| `G3-HS-02` | Same Haskell scope | **No raw `(Text, Text, ...)` or `(String, String, ...)` coordinate tuples** in `Map`/`Set`/list/function signatures (enforces `ModuleOwnerKey`, `NativeGroupKey`, `CurrentHomeGroupKey`). |
| `G3-HS-03` | Same Haskell scope | **No 3+ positional `Text`/`String`/`ByteString`/`Name` arguments** in `data` constructors (catches `CertifiedPackageEvidence !Text !Text !Text`, `PackageOwner T.Text T.Text T.Text`, `BashQuoteAuthority Name Name Name`). |
| `G3-HS-04` | `CertifiedProducts.hs`, `ExecutionProjection.hs`, `OriginalProductRoots.hs`, `StageNativeInventory.hs` | **Zero interior `T.pack`/`T.unpack` and zero interior `canonicalDigest`/`canonicalBytesDigest`** outside the single codec/parse boundary. |
| `G3-RS-01` | `certified_products.rs`, `declaration_context.rs`, `admission.rs`, `resident.rs`, `source_admission.rs`, `owned_workbench.rs`, `resident_workbench.rs`, `lineage.rs` | **No raw 3+ element tuple types** in function signatures, struct/enum fields, or `Result`/`Option`/`Vec`/`Iterator<Item = ...>` types, and **no unlabeled 2-tuple returns** where both elements are domain IDs/strings (`(ScopeId, Arc<RuntimeLexicalScopeLease>)`, `(SessionId, ScopeId)`, `(String, ScopeId)`, `Option<(String, Option<bool>)>`). |
| `G3-RS-02` | `certified_products.rs`, `declaration_context.rs` | **No `ReceiptImportOwner::Source { .. }` wildcard field dropping** (`original_ordinal` and `binder` must be bound or converted via `SourceReceiptQuery::from_import`), and **no `Option<PriorNativeProductReference>`**. |
| `G3-RS-03` | `lineage.rs`, `resident_workbench.rs`, `owned_workbench.rs` | **No interior `split_once(':')` on checkpoint tokens** outside `CheckpointToken::parse_in_namespace`, **no dummy `Box::new(\|\| {})` closures**, and **no `workbench: Option<ResidentWorkbench>`**. |

### 2. Rust Compiler / Clippy Gates on Touched Modules

Add `#![deny(clippy::type_complexity, clippy::too_many_arguments)]` (or module-level `#[deny(...)]`) to the touched G3 Rust modules (`certified_products.rs`, `admission.rs`, `owned_workbench.rs`, `lineage.rs`) so `just lint` mechanically rejects complex nested tuples and 8-argument positional functions.
