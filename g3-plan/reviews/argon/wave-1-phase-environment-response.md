# Argon response (Revision 7): compiler input provenance, owner-validated phase authority, pre-knot HPT installation, single-allocation Session transitions, and authenticated product lookup (`90d1e84d41`, `ARGON-W1-20`–`ARGON-W1-24`)

This revision applies the confined Revision 7 corrections ([`wave-1-phase-environment-revision-6-review.md`](../astra/wave-1-phase-environment-revision-6-review.md), `R6-ASTRA-01`–`R6-ASTRA-03`) to [Argon's phase-environment and source-provenance response](wave-1-phase-environment-response.md) against `/srv/swarm/checkouts/tidepool-g3-w1-bash-20261026` at `90d1e84d41` (production commit `e74d4769df`, test commit `5f3cca4863`), keeping the accepted owner-validated `PhaseHomeAuthority`, World cold/warm authority threading, and source-basis contracts intact while closing `R6-ASTRA-01`, `R6-ASTRA-02`, and `R6-ASTRA-03`:

1. **`R6-ASTRA-01` — Allocate each Session value interface once; preserve the two real Session acquisition routes (`§2.2`, `§2.4.B`, `GhcPipeline.hs:11120–11150`)**:
   - **Checked exact branch (`Just admitted | scopePurpose admitted /= NoCheckedPurpose` at `GhcPipeline.hs:11121–11133`)**: selects `artifacts` from `scopeValueInterfaces admitted` and `selected` from `sppVerifiedClosureRef`, hydrates **once** via `hydrated <- hydrateInterfaceInputsForPhase authority0 selected` (which typechecks `DecodedCheckedValueInterface` in `hydrateOriginalInterfaces` and captures the hydrated `SessionHomeInterface` allocation via `captureHydratedSessionInterface` without decoding a second time), installs `CheckedValueLexicalInputs` via `installLexicalInterfaces`, and advances `authority0 -> advancePhaseHomeAuthority authority0 hydrated -> advancePhaseAuthorityEnvironment ... (installedLexicalEnvironment installed)`. It **never** calls `injectSessionScopeWithCaptures`.
   - **Legacy Session branch (`_` at `GhcPipeline.hs:11134–11149`)**: selectively injects `needed` values **once, first** via `(injectedEnv, captured) <- injectSessionScopeWithCaptures (sppSessionScope { ssValIfaces = needed }) (phaEnvironment authority0)` (producing the single `HomeModInfo` allocation and `CapturedSessionInterface` per value module), sets `authorityAfterInject = authority0 { phaEnvironment = injectedEnv }`, selects `(rows, products)` via `selectPhaseInterfaceInputs`, retains `actualProducts` via `retainCompletedModuleInterface`, builds `inputs` via `captureCompletedInterfaceInputs`, validates and retains `owner <- retainInstalledInterfaceInputsForPhase authorityAfterInject inputs` (verifying `makeStableName` in `IO` against `captured` and installing any absent Category 1 `actualProducts` homes into `hsc_HPT`), installs `CheckedValueLexicalInputs`, and advances `authorityAfterInject -> advancePhaseHomeAuthority authorityAfterInject owner -> advancePhaseAuthorityEnvironment ... (installedLexicalEnvironment installed)`.
   - `advancePhaseAuthorityEnvironment` is restricted to transitions that preserve existing HPT home allocations (`installLexicalInterfaces`, `installRetainedUnfoldingsPlugin`), never `injectSessionScopeWithCaptures`.
2. **`R6-ASTRA-02` — Distinguish installed vs. available roster homes in `PhaseModuleHome` and install every selected phase home into `hsc_HPT` before knot construction (`§2.2`, `§2.3`, `ExactHydration.hs:1715–1785`, `GhcPipeline.hs:6543–6577`)**:
   - `PhaseModuleHome` distinguishes `PhaseBootHome !HomeModInfo`, `PhaseInstalledOrdinaryHome !HomeModInfo` (already present in `phaEnvironment` with its incoming linkable preserved), and `PhaseAvailableOrdinaryHome !HomeModInfo` (an ordinary non-`SOURCE`-dependent home from `authoritativeHomesFor completed` that was absent from the incoming frontend `hsc_HPT`, carrying `emptyHomeModInfoLinkable` and not eagerly installed into `hsc_HPT` during Make).
   - At the demanded hydration/restoration boundary (`selectPreKnotCompletedHome`, `selectPreKnotDecodedHome`, `hydrateInterfaceInputsForPhase`, `retainInstalledInterfaceInputsForPhase`, `restoreHydratedInterfacePhase`), selecting either `PhaseInstalledOrdinaryHome present` or `PhaseAvailableOrdinaryHome present` **always installs `present` into the current `HscEnv` via `addToHpt` before `hydrateOriginalInterfaces` ties `fixIO` knots** (both for `CompletedHomeInterface owner` rows and for `DecodedTypeInterface decoded` rows matching a validated `phaModuleHomes` entry), and `advancePhaseHomeAuthority` promotes newly installed homes to `PhaseInstalledOrdinaryHome`.
3. **`R6-ASTRA-03` — Retain the exact `hydratedInterfaceProduct` algorithm (`ExactHydration.hs:1801–1815`) and `HydratedInterfaceClosure` row shape (`ExactHydration.hs:1628–1636`) (`§2.2`)**:
   - `hydratedInterfaceProduct` keeps the exact algorithm at `ExactHydration.hs:1801–1815`: it authenticates `[artifact]` with `selectVerifiedValueInterfaces inputs [artifact]` or `selectVerifiedExactInterfaceProducts inputs [artifact]`, looks up `(verified, _) :: (VerifiedExactInterface, [ExactIfaceArtifact])` in `captured` (`closureSelectionInputs closure`) by exact `(exactUnit artifact, exactModule artifact)` key, and replaces **only** the `HomeModInfo` projection with `Map.lookup key heiPhaseHomes`.
   - Every pattern match on `HydratedInterfaceClosure` rows uses the actual `90d1e84d41` representation `(VerifiedHydratedInterface artifact compiler body issuer, aliases)` where `compiler :: HydratedCompilerInterface` (`OwnedHomeInterface !CompletedInterfaceOwner | UnownedThinHomeInterface !HomeModInfo`) is inside `VerifiedHydratedInterface` and the second tuple element is `aliases :: [ExactIfaceArtifact]`.

---

## 1. Answers to Astra's Joint-Review Questions & Root-Cause Proof (`ARGON-W1-20`)

### 1.1 Concrete Answers to the Three Joint-Review Questions (`wave-1-phase-environment-review.md:107–124`)

1. **Question 1 (`CompilePlan` hooks and `wppResolveTargetInputs`)**:
   - **Agreed.** Delete `cpBeforeModule`, `cpAfterLoad`, `cpFinalEnv`, `ModulePhaseInputs`, and `wppResolveTargetInputs` from `Tidepool.GhcPipeline` (`GhcPipeline.hs:4571–4641`).
   - Replace them with a closed data plan (`PhaseEnvironmentPlan` in `§2.2`) whose interpreter functions (`afterLoadPhaseEnvironment`, `beforeModulePhaseEnvironment`, `finalizeCycleResultEnvironment` in `§2.3`–`§2.6`) own incoming phase validation, checked phase-home selection (`selectPhaseSupportHomes`), selective Session value-interface hydration, cold/warm target demand acquisition (`AcquiredWorldTargetInputs`), post-selection hydrated-interface phase binding (`bindHydratedInterfacePhase`), and post-selection alias resolution (`WorldCellResolvedInputs`).
2. **Question 2 (Selected physical header roots, graph-demanded physical sources, and projector refusal)**:
   - **Agreed.** `readWorldImportBasis` (`GhcPipeline.hs:1464–1611`) includes non-authored `DirectHeaderSourceRoot` home imports alongside `lexicalRoots` and `quoteRoots` in its initial `roots`, while `completeWorldImportBasis` (`§3.2`) discovers any additional `GraphDemandedSourceCandidate` physical modules from `modGraphRaw` after the initial downsweep and validates them through `qualifyWorldImportSources` (`validateCanonicalSourceInputs`) before projection (`§3.3`).
   - Unauthorized source-less imports (whether `AuthoredCurrent` on `Target` or imported by a fresh module `F.hs` when the module was already in `pvDownsweepExcludes` via `TYPE` closure) are explicitly refused by `readWorldImportBasis` and `projectWorldImportBasis` (`§3.4`).
3. **Question 3 (Deletion checks and behavioral gates in the same parcel)**:
   - **Agreed.** The same parcel enforces removal of `CompilePlan` (`cpBeforeModule`, `cpAfterLoad`, `cpFinalEnv`), `ModulePhaseInputs`, `wppResolveTargetInputs`, `hydrateWorldCellResolvedInputs`, `readWorldSourceInputs`, and `WorldSourceClosureEntry` (extending `G3-C01` in `scripts/check-g3-contracts.py`) and passes the 3-part behavioral gate (`§5`), including the 6 registered Session gate tests in `bridge/haskell/test-source-boot/Main.hs:35–41`.

### 1.2 Proof of Why `local-shadowed-quoter` (`Attempt 17`) Fails at `Tidepool.Effects.Core` (`90d1e84d41`)

In `/srv/swarm/checkouts/tidepool-g3-w1-bash-20261026` at `90d1e84d41`:

1. **Initial pre-downsweep admission (`GhcPipeline.hs:1464–1736, 3200–3214`)**:
   - In `local-shadowed-quoter` (`RequestInputsTest.hs:3126–3177`), `Tidepool/Effects/Core.hs` is present on disk and is a selected `SourceOriginal` in `facts`.
   - `Tidepool.Effects.Core`'s transitive `TYPE` closure (`entries` from `readWorldTypeInputs`) contains **23 home modules**, of which **9 are source-less `SourceOriginal`s** (`Tidepool.Acceptor`, `Tidepool.Base`, `Tidepool.Cbor`, `Tidepool.Codec`, `Tidepool.Data.Map`, `Tidepool.Data.Set`, `Tidepool.Data.Vector`, `Tidepool.Effects.Internal`, `Tidepool.Located`) that have no `.hs` file on disk.
   - `readWorldImportBasis` (`GhcPipeline.hs:1544–1591`) checks `findImportedModule sourceEnvironment` under captured search roots, classifying `Tidepool.Effects.Core` as `PhysicalWorldImportCandidate` and those 9 source-less dependencies as `AdmittedSourcelessOriginal PhysicalParentClosureCandidate`.
   - `qualifyWorldImportSources` (`GhcPipeline.hs:1616–1653`) builds `proofs` from `PhysicalWorldImportCandidate` entries only (`{Tidepool.Effects.Core}`). Inside `validateCanonicalSourceInputsWithViews` (`GhcPipeline.hs:10661, 10726`), those 9 source-less modules are in `excluded = inputArtifacts Set.\\ proofs` and receive virtual `.hi` locations via `installExactFinderLocations`. Initial qualification succeeds (`qualified_source_owners=1`).
2. **Competing post-downsweep reclassification (`ExactScope.hs:2737–2798`, `GhcPipeline.hs:5955–5961, 10474–10562`)**:
   - At `GhcPipeline.hs:5959`, `runCompileCycle` calls `captureHeldWorldSourceSelection`, which ignores `worldImportCandidates imports` and calls `readWorldSourceInputs owner previous facts (Set.toAscList demanded)` (`ExactScope.hs:2737`).
   - `readWorldSourceInputs` loads the 23-module `TYPE` closure of `Tidepool.Effects.Core` via `readWorldTypeInputs` and classifies **every** module in that `TYPE` closure whose `worldTypeEntryEvidence` is `ModuleInterfaceEvidence proof` with `isSourceOriginal (canonicalOrigin proof)` as `Just proof` in `worldSourceEntryProof` (`ExactScope.hs:2765–2772`)—**without checking whether the module is `PhysicalWorldImportCandidate` or `AdmittedSourcelessOriginal`**.
   - `captureHeldWorldSourceSelection` (`GhcPipeline.hs:10496–10502`) puts all 10 `SourceOriginal` modules (`Tidepool.Effects.Core` + its 9 source-less children) into `proofs`.
   - Inside `validateCanonicalSourceInputsWithViews` (`GhcPipeline.hs:10661`), `excluded = inputArtifacts Set.\\ proofs` **drops all 9 source-less children** because they are now in `proofs`.
   - When `validateCanonicalSourceInputsWithViews` runs `depanalSourceModules excluded` (`GhcPipeline.hs:10673`) and checks `resolutions == expected` for `Tidepool.Effects.Core` (`10700–10703`), `Tidepool.Effects.Core`'s imports of those 9 source-less children fail resolution, throwing `ExecutionSourceResolutionChanged ("main", "Tidepool.Effects.Core")` -> `WorldCellUnavailable`.

---

## 2. Single Owner for Compiler Phase Environments (`ARGON-W1-21`)

### 2.1 Why Owner-Validated `PhaseHomeAuthority`, Pre-Knot HPT Installation, Single-Allocation Session Transitions, and Authenticated Product Lookup Are Required

Tracing `90d1e84d41` across `ExactHydration.hs:1628–1850`, `ExactScope.hs:2707`, `Session.hs:400–486`, and `GhcPipeline.hs:1341, 1774, 3607–3672, 3729, 3913, 3917, 6517–6600, 8391, 10393, 10722, 10814, 10984, 11100–11155` establishes the exact boundary for phase-home selection, pre-knot HPT installation, Session allocation identity, product projection, and authority transitions:

1. **Gap 1 — Preference authority must come only from owner-validated homes, never from a bare `HscEnv` or an `eltsHpt` scan**:
   - Generic hydration (`hydrateInterfaceInputs`, `hydrateInterfaceInputsWithPrior`, `retainInstalledInterfaceInputs`, `restoreHydratedInterfaceEnvironment`) also serves callers outside a validated `runCompileCycle` phase (`ExactScope.hs:2707`, `GhcPipeline.hs:1774, 3729, 3913, 3917, 8391, 10393, 10722, 10814, 10984`, and `FatIfaceExactTest.hs`), which pass `Nothing :: Maybe PhaseHomeAuthority`.
   - Inside `runCompileCycle`, `issuePhaseHomeAuthority` must populate `phaModuleHomes` **exclusively** from owner-validated homes:
     1. `authoritativeHomesFor completed` (`finalizedModulesRef` minus `acceptedNames`, unioned with `selectedLoadHomes` minus `acceptedCandidates`), validated by `restoreAuthoritativeHomeAndClassify`;
     2. Make-owned `sourceDependentOwners` present in `hsc_HPT` (fresh modules in a `SOURCE` / `.hs-boot` SCC during `MakeModuleFrontend` or `CheckedModuleFrontend`), validated against `makeBootOwned`, home unit, `acceptedCandidates`, and nonzero `mi_iface_hash`;
     3. Explicit post-load admitted execution homes in `admittedExecutionHomesRef` (populated at the end of `afterLoadPhaseEnvironment` from `pepAcceptedCandidates` installed by `installPreparedInterface` and `executionOriginalModules` whose bytecode was attached by `attachBcoLinkables`), validated during `CheckedModuleFrontend`.
   - Unrelated `HsSrcFile` custody sitting in `eltsHpt` must **never** be promoted into `phaModuleHomes` merely by being present; remaining `eltsHpt` entries are inspected only to refuse unowned `HsBootFile` / `HsSigFile` homes.
2. **Gap 2 — `PhaseModuleHome` must distinguish installed vs. available roster homes, and every selected home must be installed into `hsc_HPT` before knot construction (`R6-ASTRA-02`)**:
   - During `MakeModuleFrontend` or `CheckedModuleFrontend`, an ordinary non-`SOURCE`-dependent home in `authoritativeHomesFor completed` that is absent from the incoming `hsc_HPT` must not be eagerly installed into `hsc_HPT` (`restoreAuthoritativeHome` at `GhcPipeline.hs:6553–6557`), so `PhaseModuleHome` records it as `PhaseAvailableOrdinaryHome (home { hm_linkable = emptyHomeModInfoLinkable })`, distinct from an already-installed `PhaseInstalledOrdinaryHome present`.
   - When that home is subsequently demanded at the pre-knot hydration/restoration boundary (`selectPreKnotCompletedHome`, `selectPreKnotDecodedHome`, `hydrateInterfaceInputsForPhase`, `retainInstalledInterfaceInputsForPhase`, `restoreHydratedInterfacePhase`), the selector **must install `present` into the current `HscEnv` via `addToHpt` before `hydrateOriginalInterfaces` ties `fixIO` knots** (both for `CompletedHomeInterface owner` rows and for `DecodedTypeInterface decoded` rows), so the new lazy `ModDetails` knots capture `present` in `hsc_HPT` with `emptyHomeModInfoLinkable` when previously absent (or with its preserved incoming linkable when `PhaseInstalledOrdinaryHome`).
3. **Gap 3 — Session must allocate each value interface once (`R6-ASTRA-01`, `GhcPipeline.hs:11120–11150`, `Session.hs:400–486`)**:
   - `injectSessionScopeWithCaptures` (`Session.hs:445–486`) decodes bytes, constructs a new `ModIface`/`HomeModInfo`, and overwrites the HPT entry. Calling `injectSessionScopeWithCaptures` after hydrating or installing a `SessionHomeInterface` replaces the authenticated allocation in `hsc_HPT` while leaving earlier captures/handles pointing to the displaced allocation.
   - Preserving the two real owner routes in `GhcPipeline.hs:11120–11149` avoids double allocation:
     - **Checked exact input (`scopePurpose admitted /= NoCheckedPurpose`)**: selects `artifacts` from `scopeValueInterfaces admitted` and `selected` from `sppVerifiedClosureRef`, hydrates **once** under `authority0` (`hydrateInterfaceInputsForPhase`), installs `CheckedValueLexicalInputs`, and threads the resulting handle/authority without calling `injectSessionScopeWithCaptures`.
     - **Legacy Session input**: selectively injects `needed` values **once, first** via `injectSessionScopeWithCaptures` on `phaEnvironment authority0`, then selects phase products using the returned `captured` allocations (`selectPhaseInterfaceInputs`), retains completed products (`retainCompletedModuleInterface`), builds the captured closure (`captureCompletedInterfaceInputs`), retains installed inputs under `authorityAfterInject` (`retainInstalledInterfaceInputsForPhase`), installs `CheckedValueLexicalInputs`, and advances the phase authority.
4. **Gap 4 — Retain the exact `hydratedInterfaceProduct` algorithm (`ExactHydration.hs:1801–1815`) and `HydratedInterfaceClosure` row shape (`1628–1636`) (`R6-ASTRA-03`)**:
   - `selectVerifiedExactInterfaceProducts` (`ExactHydration.hs:534`) returns `Either String [VerifiedExactInterface]` whereas `selectVerifiedValueInterfaces` (`546`) returns `Either String [(ExactIfaceArtifact, ModIface)]`. `hydratedInterfaceProduct` (`ExactHydration.hs:1801–1815`) uses those selectors solely to authenticate the requested alias, then looks up `(verified, _) :: (VerifiedExactInterface, [ExactIfaceArtifact])` in `captured` (`closureSelectionInputs closure`) by exact `(exactUnit artifact, exactModule artifact)` key, and replaces **only** the `HomeModInfo` projection with `Map.lookup key heiPhaseHomes`.
   - Every pattern match on `HydratedInterfaceClosure` rows preserves the exact `90d1e84d41` representation `(VerifiedHydratedInterface artifact compiler body issuer, aliases)` where `compiler :: HydratedCompilerInterface` (`OwnedHomeInterface !CompletedInterfaceOwner | UnownedThinHomeInterface !HomeModInfo`) is inside `VerifiedHydratedInterface` and the second tuple element is `aliases :: [ExactIfaceArtifact]`.

### 2.2 Closed Phase-Environment Plan, `PhaseHomeAuthority`, & `HydratedExactInterfaces` Ownership (`Tidepool.GhcPipeline` & `Tidepool.ExactHydration`)

The following proposed declarations replace `CompilePlan` (`cpBeforeModule`, `cpAfterLoad`, `cpFinalEnv`), `ModulePhaseInputs`, `wppResolveTargetInputs`, and `hydrateWorldCellResolvedInputs`, and carry `PhaseHomeAuthority` through pre-knot installation, `HydratedExactInterfaces` consumption, and every phase transition while preserving `[(String, WorldDemandBinding)]` (`GhcPipeline.hs:3961`) and immutable `HydratedInterfaceClosure` custody:

```haskell
-- PROPOSAL (Tidepool.GhcPipeline):
-- Replaces CompilePlan (GhcPipeline.hs:4611–4641) and ModulePhaseInputs (4571–4576).
data PhaseEnvironmentPlan = PhaseEnvironmentPlan
  { pepLoadGraph :: !ModuleGraph
  , pepSummaries :: !(Ghc [ModSummary])
  , pepKeepPrivateResult :: !Bool
  , pepResultBinders :: ![String]
  , pepAcceptedCandidates :: !(Map.Map ModuleName AdmittedSourceCandidate)
  , pepRegime :: !PhaseRegimePlan
  , pepResultBoundary :: !(ResultBoundary -> Ghc ())
  }

data PhaseRegimePlan
  = OrdinaryPhasePlan
  | ExactScopePhasePlan
      { esppScope :: !ExactScope
      , esppHydrated :: !HydratedExactInterfaces
      }
  | WorldPhasePlan
      { wppDirectory :: !FilePath
      , wppObservation :: !SourceGraphObservation
      , wppPrefix :: !(Maybe WorldCellPrefix)
      , wppPrefixImports :: !WorldPrefixLexicalOwners
      , wppCompletedBasis :: !WorldImportBasis
      , wppImportHydrated :: !HydratedExactInterfaces
      , wppOperand :: !(Maybe WorldCellOperandProjection)
      , wppBasePolicy :: !RetainedContext
      , wppTargetDemand :: !WorldTargetDemandPlan
      }
  | SessionPhasePlan
      { sppSessionScope :: !SessionScope
      , sppSelectedExact :: !(Maybe ExactScope)
      , sppVerifiedClosureRef :: !(IORef (Maybe CapturedInterfaceInputs))
      , sppExecutionPlan :: !PlannedExactExecution
      , sppDeferredMods :: !(Set.Set NodeKey)
      , sppInjectedRef :: !(IORef (Set.Set ModuleName))
      , sppInjectedInterfacesRef :: !(IORef [CapturedSessionInterface])
      , sppInjectMsRef :: !(IORef Double)
      }

-- Pre-settlement target demand acquisition product: holds demanded
-- WorldDemandBinding pairs and hydrated support custody BEFORE target
-- phase-home selection, lexical projection, bindHydratedInterfacePhase,
-- and CompletedValueAliases resolution.
data AcquiredWorldTargetInputs = AcquiredWorldTargetInputs
  { awtiDemandBindings :: ![(String, WorldDemandBinding)]
  , awtiConsumerOffset :: !Int
  , awtiTypeClosure :: ![WorldTypeClosureEntry]
  , awtiHydratedInterfaces :: !HydratedExactInterfaces
  , awtiSessionCaptures :: ![CapturedSessionInterface]
  }

-- Post-settlement target demand product: issued only AFTER
-- installPhaseSupportInterfaces, target WorldLexicalInputs installation, and
-- bindHydratedInterfacePhase have produced the settled target handle, and
-- hydrateCompletedValueAliases has resolved aliases against that handle.
data WorldCellResolvedInputs = WorldCellResolvedInputs
  { wcriDemandBindings :: ![(String, WorldDemandBinding)]
  , wcriConsumerOffset :: !Int
  , wcriTypeClosure :: ![WorldTypeClosureEntry]
  , wcriHydratedInterfaces :: !HydratedExactInterfaces
  , wcriSessionCaptures :: ![CapturedSessionInterface]
  , wcriCompletedValueAliases :: !CompletedValueAliases
  }

worldDemandAliasRequests
  :: [(String, WorldDemandBinding)]
  -> [(String, SymbolIdentity, ExactIfaceArtifact)]
worldDemandAliasRequests inputs =
  [ (name, worldDemandSymbol binding, worldDemandArtifact binding)
  | (name, binding) <- inputs
  , worldNeedsAlias binding
  ]

data WorldTargetDemandMode
  = WorldTargetFullDemand
      { wtdmOwner :: !ExactInputOwner
      , wtdmFacts :: !WorldInputFacts
      , wtdmAccumulatedRef :: !(IORef HydratedInterfaceClosure)
      , wtdmConsumerOffset :: !Int
      , wtdmBaseScope :: !(SegmentDemandScope WorldDemandBinding)
      , wtdmOperandProjection :: !(Maybe WorldCellOperandProjection)
      , wtdmRequestTypes :: !(Maybe RequestTypeSignatures)
      , wtdmInputAnnotation :: !(Maybe (Int, CheckedSignature))
      , wtdmDeclarationImports :: ![(Module, Fingerprint, [AvailInfo])]
      , wtdmOriginalPurpose :: !CompilePurpose
      , wtdmSourceDemand :: !WorldSourceDemand
      }
  | WorldTargetEmptyNameDemand

data WorldTargetDemandPlan = WorldTargetDemandPlan
  { wtdpTargetModule :: !ModuleName
  , wtdpTargetPath :: !FilePath
  , wtdpParsedDemand :: !ParsedModuleDemand
  , wtdpMatchedDriver :: !MatchedImportDriver
  , wtdpMode :: !WorldTargetDemandMode
  , wtdpNativeAnnotationsRef :: !(IORef (Maybe ResolvedNativeSlots))
  , wtdpAcquiredRef :: !(IORef (Maybe AcquiredWorldTargetInputs))
  , wtdpResolvedRef :: !(IORef (Maybe WorldCellResolvedInputs))
  }
```

In `Tidepool.ExactHydration` (`ExactHydration.hs:20, 1628–1850`), `PhaseHomeAuthority` and `HydratedExactInterfaces` remain opaque. Non-phase callers pass `Nothing` (`hydrateInterfaceInputs`, `hydrateInterfaceInputsWithPrior`, `retainInstalledInterfaceInputs`, `restoreHydratedInterfaceEnvironment`), which never prefers an existing HPT entry over `CompletedHomeInterface owner`. Validated compiler-phase callers pass `PhaseHomeAuthority` (`hydrateInterfaceInputsForPhase`, `hydrateInterfaceInputsWithPriorForPhase`, `retainInstalledInterfaceInputsForPhase`, `restoreHydratedInterfacePhase`), which governs pre-knot installation (installing every selected home into `hsc_HPT` before `hydrateOriginalInterfaces` ties `fixIO` knots), populates `heiPhaseHomes` separately from immutable `heiClosure`, preserves `hydratedExactInterfaces` (`ExactHydration.hs:1697–1703`) and `hydratedInterfaceProduct` (`1801–1815`) with their exact `90d1e84d41` row shapes and alias-selection algorithm, and performs `SessionHomeInterface` `StableName` checks in `IO` without `unsafePerformIO`:

```haskell
-- PROPOSAL (Tidepool.ExactHydration, updating HydratedExactInterfaces at 1689–1815,
-- hydrateInterfaceInputs at 1716–1751, retainInstalledInterfaceInputs at 1760–1780,
-- restoreHydratedInterfaceEnvironment at 1785–1799, and adding PhaseHomeAuthority,
-- advancePhaseHomeAuthority, advancePhaseAuthorityEnvironment, and bindHydratedInterfacePhase):

-- Distinguishes:
-- * PhaseBootHome: an active Make-owned HsBootFile home in hsc_HPT;
-- * PhaseInstalledOrdinaryHome: an ordinary HsSrcFile home already installed in
--   phaEnvironment (with its incoming linkable and any SOURCE-retied ModDetails);
-- * PhaseAvailableOrdinaryHome: an ordinary non-SOURCE-dependent home from the
--   cycle's validated roster (authoritativeHomesFor) that was absent from the
--   incoming frontend hsc_HPT (carrying emptyHomeModInfoLinkable, not eagerly
--   installed during Make, and installed into hsc_HPT before knot tying if demanded).
data PhaseModuleHome
  = PhaseBootHome !HomeModInfo
  | PhaseInstalledOrdinaryHome !HomeModInfo
  | PhaseAvailableOrdinaryHome !HomeModInfo

-- Opaque authority issued only by runCompileCycle from owner-validated homes
-- (authoritativeHomesFor, Make-owned sourceDependentOwners, and post-load
-- admittedExecutionHomesRef), never from a bare HscEnv or eltsHpt scan.
data PhaseHomeAuthority = PhaseHomeAuthority
  { phaEnvironment :: !HscEnv
  , phaModuleHomes :: !(Map.Map ModuleName PhaseModuleHome)
  , phaDirectOrdinaryImports :: !(Set.Set Module)
  }

data HydratedPhaseHome
  = HydratedSelectedHome !HomeModInfo
  | HydratedBootShadowed

-- Opaque hydrated handle carrying:
-- 1. heiEnvironment: the HscEnv with phase-selected homes installed;
-- 2. heiClosure: immutable HydratedInterfaceClosure custody
--    (Map.Map (String, String) (VerifiedHydratedInterface, [ExactIfaceArtifact]))
--    for hydratedExactInputs, accumulateHydratedInterfaces, hydratedClosureAsCapturedInputs,
--    and captureCompletedInterfaceInputs;
-- 3. heiPhaseHomes: the phase-selected HomeModInfo per (unit, module) key for
--    hydratedExactInterfaces, hydratedInterfaceProduct, and bindHydratedInterfacePhase.
data HydratedExactInterfaces = HydratedExactInterfaces
  { heiEnvironment :: !HscEnv
  , heiClosure :: !HydratedInterfaceClosure
  , heiPhaseHomes :: !(Map.Map (String, String) HydratedPhaseHome)
  }

hydratedExactEnvironment :: HydratedExactInterfaces -> HscEnv
hydratedExactEnvironment = heiEnvironment

-- Returns immutable product custody (heiClosure), never phase-local
-- SOURCE-retied homes or phase linkables.
hydratedExactInputs :: HydratedExactInterfaces -> HydratedInterfaceClosure
hydratedExactInputs = heiClosure

-- Preserves the exact 90d1e84d41 signature and HydratedInterfaceClosure row shape
-- (ExactHydration.hs:1631–1635, 1697–1700) while projecting the phase-selected
-- HomeModInfo from heiPhaseHomes.
hydratedExactInterfaces :: HydratedExactInterfaces -> [(ExactIfaceArtifact, HomeModInfo)]
hydratedExactInterfaces HydratedExactInterfaces
  { heiClosure = HydratedInterfaceClosure rows
  , heiPhaseHomes
  } =
    [ (artifact, selectedHome)
    | (key, (VerifiedHydratedInterface artifact _ _ _, _)) <- Map.toAscList rows
    , Just (HydratedSelectedHome selectedHome) <- [Map.lookup key heiPhaseHomes]
    ]

-- Preserves the exact 90d1e84d41 algorithm and signature (ExactHydration.hs:1801–1815):
-- 1. Authenticates the requested alias via selectVerifiedValueInterfaces or
--    selectVerifiedExactInterfaceProducts on closureSelectionInputs closure;
-- 2. Obtains (verified, _) :: (VerifiedExactInterface, [ExactIfaceArtifact]) from
--    captured by exact (exactUnit artifact, exactModule artifact) key;
-- 3. Replaces ONLY the HomeModInfo projection with Map.lookup key heiPhaseHomes.
hydratedInterfaceProduct
  :: HydratedExactInterfaces
  -> ExactIfaceArtifact
  -> Either String (VerifiedExactInterface, HomeModInfo)
hydratedInterfaceProduct HydratedExactInterfaces
  { heiClosure = closure@(HydratedInterfaceClosure rows)
  , heiPhaseHomes
  } artifact = do
    let key = (exactUnit artifact, exactModule artifact)
        inputs@(CapturedInterfaceInputs captured) = closureSelectionInputs closure
    if checkedValueOwner artifact
      then do _ <- selectVerifiedValueInterfaces inputs [artifact]; pure ()
      else do _ <- selectVerifiedExactInterfaceProducts inputs [artifact]; pure ()
    (verified, _) <- maybe (Left "hydrated selection lacks its captured interface") Right
      (Map.lookup key captured)
    case Map.lookup key rows of
      Just (VerifiedHydratedInterface _ (OwnedHomeInterface _) _ _, _) ->
        case Map.lookup key heiPhaseHomes of
          Just (HydratedSelectedHome selected) ->
            Right (verified, selected)
          Just HydratedBootShadowed ->
            Left "hydrated selection conflicts with active boot home"
          Nothing ->
            Left "hydrated selection lacks its actual HOME association"
      Just (VerifiedHydratedInterface _ (UnownedThinHomeInterface _) _ _, _) ->
        Left "hydrated selection lacks its actual HOME association"
      Nothing ->
        Left "hydrated selection lacks its captured interface"

-- Threads the updated HscEnv and any newly installed Category 1 ordinary nonzero
-- homes from a HydratedExactInterfaces handle into PhaseHomeAuthority.
-- Any home in hydratedExactInterfaces hydrated is now installed in hydratedExactEnvironment
-- hydrated, so PhaseAvailableOrdinaryHome entries demanded in this step are promoted to
-- PhaseInstalledOrdinaryHome while existing PhaseInstalledOrdinaryHome / PhaseBootHome
-- entries are preserved.
advancePhaseHomeAuthority
  :: PhaseHomeAuthority -> HydratedExactInterfaces -> PhaseHomeAuthority
advancePhaseHomeAuthority authority hydrated =
  let newlyInstalled = Map.fromList
        [ (moduleName (mi_module (hm_iface home)), PhaseInstalledOrdinaryHome home)
        | (artifact, home) <- hydratedExactInterfaces hydrated
        , not (checkedValueOwner artifact)
        , mi_iface_hash (mi_final_exts (hm_iface home)) /= fingerprint0
        ]
      mergeHome existing newHome = case existing of
        PhaseBootHome boot -> PhaseBootHome boot
        PhaseInstalledOrdinaryHome installed -> PhaseInstalledOrdinaryHome installed
        PhaseAvailableOrdinaryHome _ -> newHome
  in authority
    { phaEnvironment = hydratedExactEnvironment hydrated
    , phaModuleHomes = Map.unionWith mergeHome (phaModuleHomes authority) newlyInstalled
    }

-- Updates phaEnvironment ONLY after non-HPT environment transitions that preserve
-- existing HPT home allocations (e.g. installLexicalInterfaces,
-- installRetainedUnfoldingsPlugin). Must NEVER wrap injectSessionScopeWithCaptures.
advancePhaseAuthorityEnvironment
  :: PhaseHomeAuthority -> HscEnv -> PhaseHomeAuthority
advancePhaseAuthorityEnvironment authority nextEnv =
  authority { phaEnvironment = nextEnv }

-- Three-category pre-knot selection and HPT installation for a CompletedInterfaceOwner:
-- * Verifies SessionHomeInterface allocation identity in IO via makeStableName
--   against `capturedSessionCompilerProduct capture` (no unsafePerformIO).
-- * Under Nothing (bare HscEnv outside a validated compiler phase): checks any
--   present same-name HPT entry for module/src/hash agreement, never prefers an
--   existing HPT entry over CompletedHomeInterface owner, and always installs
--   linkable-free custody (emptyHomeModInfoLinkable).
-- * Under Just authority (validated compiler phase):
--   - Demanded ordinary dependency against PhaseBootHome -> refuses immediately
--     with InterfacePhaseHomeConflict key before knot construction.
--   - Category 1 (not (checkedValueOwner artifact) && mi_iface_hash /= fingerprint0):
--     if phaModuleHomes has PhaseInstalledOrdinaryHome present or
--     PhaseAvailableOrdinaryHome present with matching Module, HsSrcFile, and equal
--     nonzero mi_iface_hash, installs `present` into `hsc_HPT env` via `addToHpt`
--     BEFORE fixIO ties any ModDetails knots (preserving Make's retied SOURCE
--     ModDetails and present's incoming hm_linkable when PhaseInstalledOrdinaryHome,
--     or installing cleanHome with emptyHomeModInfoLinkable when
--     PhaseAvailableOrdinaryHome) and returns `present` for heiPhaseHomes.
--   - Category 2 (checkedValueOwner artifact == True && mi_iface_hash == fingerprint0,
--     i.e. SessionHomeInterface capture): only matches an existing HPT entry if
--     mi_iface_hash presentIface == fingerprint0, verifies pointer identity against
--     captureHome in IO, and ALWAYS installs its authenticated SessionHomeInterface
--     HomeModInfo with emptyHomeModInfoLinkable.
selectPreKnotCompletedHome
  :: Maybe PhaseHomeAuthority
  -> (String, String)
  -> ExactIfaceArtifact
  -> CompletedInterfaceOwner
  -> HscEnv
  -> IO (HscEnv, HomeModInfo)
selectPreKnotCompletedHome maybeAuthority key artifact owner env = do
  let candidate = completedInterfaceHome owner
      iface = hm_iface candidate
      modOwner = mi_module iface
      candHash = mi_iface_hash (mi_final_exts iface)
      linkableFree = candidate { hm_linkable = emptyHomeModInfoLinkable }
      matchesPresent present =
        let presentIface = hm_iface present
        in mi_module presentIface == modOwner
          && mi_hsc_src presentIface == HsSrcFile
          && mi_iface_hash (mi_final_exts presentIface) == candHash
  unless (mi_hsc_src iface == HsSrcFile)
    (throwIO (InterfacePhaseHomeConflict key))
  case owner of
    SessionHomeInterface capture -> do
      let (_, captureHome) = capturedSessionCompilerProduct capture
      expected <- evaluate (hm_iface captureHome) >>= makeStableName
      actual <- evaluate iface >>= makeStableName
      unless (checkedValueOwner artifact && candHash == fingerprint0 && actual == expected)
        (throwIO (InterfacePhaseHomeConflict key))
    HydratedOriginalInterface _ ->
      unless (not (checkedValueOwner artifact) && candHash /= fingerprint0)
        (throwIO (InterfacePhaseHomeConflict key))
    FinalizedHomeInterface _ ->
      unless (not (checkedValueOwner artifact) && candHash /= fingerprint0)
        (throwIO (InterfacePhaseHomeConflict key))
  case maybeAuthority of
    Nothing -> do
      forM_ (lookupHpt (hsc_HPT env) (moduleName modOwner)) $ \present ->
        unless (matchesPresent present) (throwIO (InterfacePhaseHomeConflict key))
      pure
        ( hscUpdateHPT (\table -> addToHpt table (moduleName modOwner) linkableFree) env
        , linkableFree
        )
    Just authority ->
      case Map.lookup (moduleName modOwner) (phaModuleHomes authority) of
        Nothing -> do
          forM_ (lookupHpt (hsc_HPT env) (moduleName modOwner)) $ \present ->
            unless (matchesPresent present) (throwIO (InterfacePhaseHomeConflict key))
          pure
            ( hscUpdateHPT (\table -> addToHpt table (moduleName modOwner) linkableFree) env
            , linkableFree
            )
        Just (PhaseBootHome _) ->
          -- An ordinary HsSrcFile dependency actually demanded in this phase
          -- cannot be satisfied by an uncompiled HsBootFile home.
          throwIO (InterfacePhaseHomeConflict key)
        Just (PhaseInstalledOrdinaryHome present) ->
          selectAuthorizedOrdinary present
        Just (PhaseAvailableOrdinaryHome present) ->
          selectAuthorizedOrdinary present
  where
    selectAuthorizedOrdinary present = do
      let candidate = completedInterfaceHome owner
          iface = hm_iface candidate
          modOwner = mi_module iface
          candHash = mi_iface_hash (mi_final_exts iface)
          linkableFree = candidate { hm_linkable = emptyHomeModInfoLinkable }
          presentIface = hm_iface present
          presentHash = mi_iface_hash (mi_final_exts presentIface)
      unless (mi_module presentIface == modOwner
          && mi_hsc_src presentIface == HsSrcFile
          && presentHash == candHash)
        (throwIO (InterfacePhaseHomeConflict key))
      case owner of
        SessionHomeInterface capture -> do
          let (_, captureHome) = capturedSessionCompilerProduct capture
          expected <- evaluate (hm_iface captureHome) >>= makeStableName
          presentName <- evaluate presentIface >>= makeStableName
          unless (presentName == expected)
            (throwIO (InterfacePhaseHomeConflict key))
          pure
            ( hscUpdateHPT (\table -> addToHpt table (moduleName modOwner) linkableFree) env
            , linkableFree
            )
        _ ->
          -- Category 1: Always install `present` into hsc_HPT env BEFORE fixIO ties
          -- any ModDetails knots (whether `present` was PhaseInstalledOrdinaryHome or
          -- PhaseAvailableOrdinaryHome), and return `present` for heiPhaseHomes.
          pure
            ( hscUpdateHPT (\table -> addToHpt table (moduleName modOwner) present) env
            , present
            )

-- Pre-knot check and installation for a DecodedTypeInterface / DecodedCheckedValueInterface
-- row in hydrateInterfaceInputsMaybe before hydrateOriginalInterfaces ties fixIO knots:
selectPreKnotDecodedHome
  :: Maybe PhaseHomeAuthority
  -> (String, String)
  -> ExactIfaceArtifact
  -> ExactCompilerInterface
  -> HscEnv
  -> IO HscEnv
selectPreKnotDecodedHome maybeAuthority key artifact product' env =
  case product' of
    CompletedHomeInterface owner ->
      fst <$> selectPreKnotCompletedHome maybeAuthority key artifact owner env
    DecodedCheckedValueInterface _ decoded _ -> do
      let modOwner = mi_module decoded
          candHash = mi_iface_hash (mi_final_exts decoded)
      unless (checkedValueOwner artifact && mi_hsc_src decoded == HsSrcFile && candHash == fingerprint0)
        (throwIO (InterfacePhaseHomeConflict key))
      forM_ maybeAuthority $ \authority ->
        forM_ (Map.lookup (moduleName modOwner) (phaModuleHomes authority)) $ \_ ->
          throwIO (InterfacePhaseHomeConflict key)
      -- Ensure no stale zero-hash HPT entry shadows fresh hydration of decoded:
      pure (hscUpdateHPT (\table -> delFromHpt table (moduleName modOwner)) env)
    DecodedTypeInterface decoded -> do
      let modOwner = mi_module decoded
          candHash = mi_iface_hash (mi_final_exts decoded)
      unless (not (checkedValueOwner artifact) && mi_hsc_src decoded == HsSrcFile)
        (throwIO (InterfacePhaseHomeConflict key))
      case maybeAuthority of
        Nothing -> pure env
        Just authority ->
          case Map.lookup (moduleName modOwner) (phaModuleHomes authority) of
            Nothing -> do
              -- R7-ASTRA-01: matching bytes do not authorize reusing an HMI's
              -- existing details knot or code. Refuse conflicting identity,
              -- then hydrate this demanded, unlisted owner freshly. Leave
              -- unrelated phase homes and the generic caller route intact.
              forM_ (lookupHpt (hsc_HPT env) (moduleName modOwner)) $ \present ->
                unless (mi_module (hm_iface present) == modOwner
                    && mi_hsc_src (hm_iface present) == HsSrcFile
                    && mi_iface_hash (mi_final_exts (hm_iface present)) == candHash)
                  (throwIO (InterfacePhaseHomeConflict key))
              pure (hscUpdateHPT (\table -> delFromHpt table (moduleName modOwner)) env)
            Just (PhaseBootHome _) ->
              throwIO (InterfacePhaseHomeConflict key)
            Just (PhaseInstalledOrdinaryHome present) ->
              installAuthorizedDecoded modOwner candHash present
            Just (PhaseAvailableOrdinaryHome present) ->
              installAuthorizedDecoded modOwner candHash present
  where
    installAuthorizedDecoded modOwner candHash present = do
      let presentIface = hm_iface present
          presentHash = mi_iface_hash (mi_final_exts presentIface)
      unless (candHash /= fingerprint0
          && mi_module presentIface == modOwner
          && mi_hsc_src presentIface == HsSrcFile
          && presentHash == candHash)
        (throwIO (InterfacePhaseHomeConflict key))
      -- Install `present` into initial HscEnv before hydrateOriginalInterfaces runs,
      -- so alreadyHydrated is True for `modOwner` and new knots capture `present`.
      pure (hscUpdateHPT (\table -> addToHpt table (moduleName modOwner) present) env)

-- Hydrates CapturedInterfaceInputs under Maybe PhaseHomeAuthority (ExactHydration.hs:1715–1751):
hydrateInterfaceInputsMaybe
  :: Maybe PhaseHomeAuthority -> HscEnv -> CapturedInterfaceInputs -> IO HydratedExactInterfaces
hydrateInterfaceInputsMaybe maybeAuthority env inputs@(CapturedInterfaceInputs rows) = do
  let verified = verifiedInterfaceProducts inputs
  forM_ verified $ \(VerifiedExactInterface _ _ _ issuer) ->
    unless (issuer == (nsUniqChar (hsc_NC env), nsNames (hsc_NC env)))
      (throwIO InterfaceNameCacheMismatch)
  initial <- foldM
    (\current (VerifiedExactInterface artifact product' _ _) ->
      selectPreKnotDecodedHome maybeAuthority (exactUnit artifact, exactModule artifact) artifact product' current)
    env
    verified
  let pending =
        [ iface
        | VerifiedExactInterface _ product' _ _ <- verified
        , iface <- case product' of
            DecodedTypeInterface decoded -> [decoded]
            DecodedCheckedValueInterface _ decoded _ -> [decoded]
            _ -> []
        ]
  ordinary <- hydrateOriginalInterfaces initial pending
  (completed, checked) <- foldM
    (\(current, captures) selected -> case selected of
      VerifiedExactInterface artifact (DecodedCheckedValueInterface session iface packages) body _ -> do
        capture <- captureHydratedSessionInterface session iface body packages (exactRequirements artifact) current
        pure (current, Map.insert (exactUnit artifact, exactModule artifact) capture captures)
      _ -> pure (current, captures))
    (ordinary, Map.empty)
    verified
  hydratedPairs <- Map.traverseWithKey
    (\key (selected@(VerifiedExactInterface artifact product' body issuer), aliases) -> do
      let (_, iface) = verifiedExactInterface selected
      home <- maybe (throwIO (InterfaceHydratedHomeMissing key)) pure
        (lookupHpt (hsc_HPT completed) (moduleName (mi_module iface)))
      unless (mi_module (hm_iface home) == mi_module iface
          && mi_hsc_src (hm_iface home) == mi_hsc_src iface
          && mi_iface_hash (mi_final_exts (hm_iface home)) == mi_iface_hash (mi_final_exts iface))
        (throwIO (InterfaceHydratedHomeMismatch key))
      compiler <- case product' of
        CompletedHomeInterface owner -> pure (OwnedHomeInterface owner)
        DecodedCheckedValueInterface{} -> case Map.lookup key checked of
          Just capture -> pure (OwnedHomeInterface (SessionHomeInterface capture))
          Nothing -> throwIO (InterfaceUnownedThinHome key)
        DecodedTypeInterface _
          | mi_iface_hash (mi_final_exts iface) == fingerprint0 ->
              pure (UnownedThinHomeInterface home)
        DecodedTypeInterface _ ->
          OwnedHomeInterface <$> makeHydratedOriginalInterface home
      let phaseHome = case compiler of
            OwnedHomeInterface _ -> Just (HydratedSelectedHome home)
            UnownedThinHomeInterface _ -> Nothing
      pure ((VerifiedHydratedInterface artifact compiler body issuer, aliases), phaseHome))
    rows
  let hydratedRows = Map.map fst hydratedPairs
      phaseHomes = Map.mapMaybe snd hydratedPairs
  pure (HydratedExactInterfaces completed (HydratedInterfaceClosure hydratedRows) phaseHomes)

-- Retains installed interface inputs under Maybe PhaseHomeAuthority (ExactHydration.hs:1760–1780):
retainInstalledInterfaceInputsMaybe
  :: Maybe PhaseHomeAuthority -> HscEnv -> HydratedInterfaceClosure -> IO HydratedExactInterfaces
retainInstalledInterfaceInputsMaybe maybeAuthority environment closure@(HydratedInterfaceClosure rows) = do
  let step (currentEnv, accPhaseHomes) (key, (VerifiedHydratedInterface artifact compiler _ issuer, _)) = do
        unless (issuer == (nsUniqChar (hsc_NC currentEnv), nsNames (hsc_NC currentEnv)))
          (throwIO InterfaceNameCacheMismatch)
        owner <- case compiler of
          OwnedHomeInterface owned -> pure owned
          UnownedThinHomeInterface _ -> throwIO (InterfaceUnownedThinHome key)
        let interface = hm_iface (completedInterfaceHome owner)
        unless (moduleUnit (mi_module interface) == homeUnitAsUnit (hsc_home_unit currentEnv))
          (throwIO (ExactContextContainsForeignHome (mi_module interface)))
        (nextEnv, selectedHome) <-
          selectPreKnotCompletedHome maybeAuthority key artifact owner currentEnv
        pure (nextEnv, Map.insert key (HydratedSelectedHome selectedHome) accPhaseHomes)
  (retainedEnv, phaseHomes) <- foldM step (environment, Map.empty) (Map.toAscList rows)
  pure (HydratedExactInterfaces retainedEnv closure phaseHomes)

-- Broad support custody restoration for a validated compiler phase:
-- Unlike demanded hydration, broad custody (wppPrefix, wppImportHydrated,
-- wppOperand, esppHydrated) may contain an HsSrcFile interface for a module M
-- that is currently a Make-owned PhaseBootHome in MakeModuleFrontend summary.
-- * If summary directly imports M as an ordinary module (M `Set.member`
--   phaDirectOrdinaryImports authority), refuse with InterfacePhaseHomeConflict key.
-- * Otherwise, M in broad custody is passive for summary: leave the PhaseBootHome
--   untouched in hsc_HPT and record HydratedBootShadowed in heiPhaseHomes.
restoreHydratedInterfacePhase
  :: PhaseHomeAuthority -> HydratedExactInterfaces -> IO HydratedExactInterfaces
restoreHydratedInterfacePhase authority (HydratedExactInterfaces original closure@(HydratedInterfaceClosure rows) _) = do
  let target = phaEnvironment authority
      a = hsc_NC original
      b = hsc_NC target
  unless ((nsUniqChar a, nsNames a) == (nsUniqChar b, nsNames b))
    (throwIO InterfaceNameCacheMismatch)
  let step (currentEnv, accPhaseHomes) (key, (VerifiedHydratedInterface artifact compiler _ _, _)) =
        case compiler of
          UnownedThinHomeInterface _ ->
            throwIO (InterfaceUnownedThinHome key)
          OwnedHomeInterface owner -> do
            let modOwner = mi_module (hm_iface (completedInterfaceHome owner))
            case Map.lookup (moduleName modOwner) (phaModuleHomes authority) of
              Just (PhaseBootHome _)
                | modOwner `Set.member` phaDirectOrdinaryImports authority ->
                    throwIO (InterfacePhaseHomeConflict key)
                | otherwise ->
                    pure (currentEnv, Map.insert key HydratedBootShadowed accPhaseHomes)
              _ -> do
                (nextEnv, selectedHome) <-
                  selectPreKnotCompletedHome (Just authority) key artifact owner currentEnv
                pure (nextEnv, Map.insert key (HydratedSelectedHome selectedHome) accPhaseHomes)
  (readyEnv, phaseHomes) <- foldM step (target, Map.empty) (Map.toAscList rows)
  pure (HydratedExactInterfaces readyEnv closure phaseHomes)

-- Validate and rebind an already-hydrated interface closure to a settled phase
-- HscEnv while preserving heiClosure (immutable product custody) and updating
-- heiPhaseHomes to the settled HPT entries. Performs SessionHomeInterface
-- allocation-identity verification in IO via makeStableName against
-- capturedSessionCompilerProduct capture.
bindHydratedInterfacePhase
  :: HydratedExactInterfaces -> HscEnv -> IO HydratedExactInterfaces
bindHydratedInterfacePhase (HydratedExactInterfaces original closure@(HydratedInterfaceClosure rows) prevPhaseHomes) settledPhase = do
  let a = hsc_NC original
      b = hsc_NC settledPhase
  unless ((nsUniqChar a, nsNames a) == (nsUniqChar b, nsNames b))
    (throwIO InterfaceNameCacheMismatch)
  phaseHomes <- fmap Map.fromList $
    forM (Map.toAscList rows) $ \(key, (VerifiedHydratedInterface artifact compiler _ _, _)) ->
      case Map.lookup key prevPhaseHomes of
        Just HydratedBootShadowed ->
          pure (key, HydratedBootShadowed)
        _ -> case compiler of
          UnownedThinHomeInterface _ ->
            throwIO (InterfaceUnownedThinHome key)
          OwnedHomeInterface owner -> do
            let expectedHome = completedInterfaceHome owner
                modOwner = mi_module (hm_iface expectedHome)
            present <- maybe (throwIO (InterfaceHydratedHomeMissing key)) pure
              (lookupHpt (hsc_HPT settledPhase) (moduleName modOwner))
            unless (mi_module (hm_iface present) == modOwner
                && mi_hsc_src (hm_iface present) == mi_hsc_src (hm_iface expectedHome)
                && mi_iface_hash (mi_final_exts (hm_iface present))
                  == mi_iface_hash (mi_final_exts (hm_iface expectedHome)))
              (throwIO (InterfacePhaseHomeConflict key))
            case owner of
              SessionHomeInterface capture -> do
                let (_, captureHome) = capturedSessionCompilerProduct capture
                unless (checkedValueOwner artifact
                    && mi_iface_hash (mi_final_exts (hm_iface present)) == fingerprint0)
                  (throwIO (InterfacePhaseHomeConflict key))
                expected <- evaluate (hm_iface captureHome) >>= makeStableName
                actual <- evaluate (hm_iface present) >>= makeStableName
                unless (actual == expected)
                  (throwIO (InterfacePhaseHomeConflict key))
              _ ->
                unless (not (checkedValueOwner artifact)
                    && mi_iface_hash (mi_final_exts (hm_iface present)) /= fingerprint0)
                  (throwIO (InterfacePhaseHomeConflict key))
            pure (key, HydratedSelectedHome present)
  pure (HydratedExactInterfaces settledPhase closure phaseHomes)
```

And in `restoreWorldCellPrefixHomesForPhase`, `restoreWorldCellPrefixForPhase`, `restoreWorldImportBasisForPhase`, and `restoreWorldCellOperandForPhase` (`GhcPipeline.hs:3607–3672`), each transition threads and returns the updated `PhaseHomeAuthority` (`advancePhaseHomeAuthority` / `advancePhaseAuthorityEnvironment`), installing any `PhaseAvailableOrdinaryHome` prefix entry into `hsc_HPT` and seeding demanded prefix roots from `sourceImportNodeKeys summary` (rather than `sourceImportOwners summary`, so `{-# SOURCE #-}` `IsBoot` imports do not falsely match `(HsSrcFile, M)` in `prefixModuleClosure`):

```haskell
-- PROPOSAL (Tidepool.GhcPipeline, updating restoreWorldCellPrefixHomes at 3607–3618,
-- restoreWorldCellPrefix at 3632–3639, restoreWorldCellPrefixFor at 3641–3665,
-- and restoreWorldCellOperand at 3668–3672 to thread PhaseHomeAuthority):
restoreWorldCellPrefixHomesForPhase
  :: PhaseHomeAuthority -> WorldCellPrefix -> IO PhaseHomeAuthority
restoreWorldCellPrefixHomesForPhase authority (WorldCellPrefix _ (PrefixHomeInterfaces homes _) _ _ _ _ _ _) =
  foldM restore authority (eltsHpt homes)
  where
    restore current home = do
      let env = phaEnvironment current
          owner = mi_module (hm_iface home)
          name = moduleName owner
      unless (moduleUnit owner == homeUnitAsUnit (hsc_home_unit env)
          && mi_hsc_src (hm_iface home) == HsSrcFile
          && mi_iface_hash (mi_final_exts (hm_iface home)) /= fingerprint0)
        (throwIO WorldCellCorrupt)
      case Map.lookup name (phaModuleHomes current) of
        Nothing -> do
          let installed = home { hm_linkable = emptyHomeModInfoLinkable }
              nextEnv = hscUpdateHPT (\table -> addToHpt table name installed) env
          pure current
            { phaEnvironment = nextEnv
            , phaModuleHomes = Map.insert name (PhaseInstalledOrdinaryHome installed) (phaModuleHomes current)
            }
        Just (PhaseBootHome _)
          | owner `Set.member` phaDirectOrdinaryImports current ->
              throwIO WorldCellCorrupt
          | otherwise ->
              -- Passive broad prefix entry shadowed by a legitimate Make boot home.
              pure current
        Just (PhaseInstalledOrdinaryHome existing) -> do
          unless (sameWorldCellHome existing home) (throwIO WorldCellCorrupt)
          -- Keep `existing` (already installed in hsc_HPT with its phase-selected
          -- ModDetails knot and incoming hm_linkable).
          pure current
        Just (PhaseAvailableOrdinaryHome available) -> do
          unless (sameWorldCellHome available home) (throwIO WorldCellCorrupt)
          -- `available` was absent from the incoming frontend HPT; install it
          -- (with emptyHomeModInfoLinkable) into hsc_HPT before prefix hydration.
          let nextEnv = hscUpdateHPT (\table -> addToHpt table name available) env
          pure current
            { phaEnvironment = nextEnv
            , phaModuleHomes = Map.insert name (PhaseInstalledOrdinaryHome available) (phaModuleHomes current)
            }

restoreWorldCellPrefixForPhase
  :: PhaseHomeAuthority -> WorldCellPrefix -> ModSummary -> IO PhaseHomeAuthority
restoreWorldCellPrefixForPhase authority prefix@(WorldCellPrefix _ _ _ _ _ prefixClosure _ lexicalOwners) summary = do
  authority1 <- restoreWorldCellPrefixHomesForPhase authority prefix
  let importedNodeKeys = sourceImportNodeKeys summary
      roots =
        [ key
        | (key, entry) <- Map.toAscList (prefixModuleClosure prefixClosure)
        , (ms_hsc_src (wcpmeSummary entry), ms_mod (wcpmeSummary entry)) `Set.member` importedNodeKeys
        ]
      visit seen [] = seen
      visit seen (key : rest)
        | key `Set.member` seen = visit seen rest
        | otherwise =
            let deps = maybe [] (Set.toList . wcpmeDependencies)
                  (Map.lookup key (prefixModuleClosure prefixClosure))
            in visit (Set.insert key seen) (deps ++ rest)
      neededKeys = visit Set.empty roots
      selected = filterClosureByKeys neededKeys (prefixInterfaceInputs prefixClosure)
  hydrated <- hydrateInterfaceInputsForPhase authority1 selected
  let authority2 = advancePhaseHomeAuthority authority1 hydrated
  env3 <- installLexicalInterfaces (phaEnvironment authority2) hydrated
    (CompletedPrefixLexicalInputs lexicalOwners Nothing)
  pure (advancePhaseAuthorityEnvironment authority2 env3)

restoreWorldImportBasisForPhase
  :: (PhaseHomeAuthority -> HydratedExactInterfaces -> IO (PhaseHomeAuthority, HydratedExactInterfaces))
  -> PhaseHomeAuthority
  -> WorldImportBasis
  -> HydratedExactInterfaces
  -> Maybe ModuleGraph
  -> IO (PhaseHomeAuthority, HydratedExactInterfaces)
restoreWorldImportBasisForPhase installPhaseSupportInterfaces authority completedBasis importHydrated lexicalGraph = do
  (authority1, phaseImportHydrated) <- installPhaseSupportInterfaces authority importHydrated
  worldLexical <- either (const (throwIO WorldCellCorrupt)) pure
    (projectWorldImportBasis lexicalGraph completedBasis)
  env2 <- installLexicalInterfaces (phaEnvironment authority1) phaseImportHydrated
    (WorldLexicalInputs worldLexical lexicalGraph)
  pure (advancePhaseAuthorityEnvironment authority1 env2, phaseImportHydrated)

restoreWorldCellOperandForPhase
  :: (PhaseHomeAuthority -> HydratedExactInterfaces -> IO (PhaseHomeAuthority, HydratedExactInterfaces))
  -> PhaseHomeAuthority
  -> Maybe WorldCellOperandProjection
  -> Maybe ModuleGraph
  -> IO (PhaseHomeAuthority, Maybe WorldCellOperandProjection)
restoreWorldCellOperandForPhase _ authority Nothing _ = pure (authority, Nothing)
restoreWorldCellOperandForPhase installPhaseSupportInterfaces authority (Just operand) lexicalGraph = do
  (authority1, phaseHydrated) <- installPhaseSupportInterfaces authority (wcopHydratedInterfaces operand)
  let phaseOperand = operand { wcopHydratedInterfaces = phaseHydrated }
  env2 <- installLexicalInterfaces (phaEnvironment authority1) phaseHydrated
    (CheckedValueLexicalInputs [worldCellOperandInterface phaseOperand] lexicalGraph)
  pure (advancePhaseAuthorityEnvironment authority1 env2, Just phaseOperand)
```

### 2.3 Issuing `PhaseHomeAuthority` Exclusively from Owner-Validated Homes & Full Make/`SOURCE` Guards (`GhcPipeline.hs:6517–6600`)

Inside `runCompileCycle`, `issuePhaseHomeAuthority` populates `phaModuleHomes` **only from owner-validated homes** (`authoritativeHomesFor completed`, Make-owned `sourceDependentOwners`, and `admittedExecutionHomesRef` during `CheckedModuleFrontend`)—never by promoting `eltsHpt (hsc_HPT validatedEnv)`. Absent non-`SOURCE`-dependent roster homes during `MakeModuleFrontend` or `CheckedModuleFrontend` are recorded as `PhaseAvailableOrdinaryHome cleanHome` (with `emptyHomeModInfoLinkable` and without eagerly installing unrelated roster entries into `hsc_HPT` during Make), and are installed into `hsc_HPT` before knot tying if demanded at the hydration/restoration boundary:

```haskell
-- PROPOSAL (Tidepool.GhcPipeline, inside runCompileCycle at 6517–6600):
admittedExecutionHomesRef <- liftIO (newIORef Map.empty)
let acceptedNames = Map.keysSet acceptedCandidates
    memoPhaseProducts = Map.fromList
      [ (moduleName owner, payloadFinalized (gmePayload entry))
      | (owner, entry) <- Map.toAscList validatedMemo
      , moduleName owner `Set.notMember` acceptedNames
      ]
    sourceDependentOwners = Set.fromList
      [ ms_mod summary
      | node@(ModuleNode _ summary) <- mgModSummaries' modGraphRaw
      , mkNodeKey node `Set.member` sourceDependents
      ]
    ordinarySourceSummaries = Map.fromListWith (++)
      [ (ms_mod summary, [summary])
      | ModuleNode _ summary <- mgModSummaries' modGraphRaw
      , ms_hsc_src summary == HsSrcFile
      ]
    plannedBootNodes = Set.fromList
      [ mkNodeKey node
      | node@(ModuleNode _ summary) <- mgModSummaries' loadGraph
      , ms_hsc_src summary == HsBootFile
      ]
    observedBootNodes = Set.fromList
      [ mkNodeKey node
      | node@(ModuleNode _ summary) <- mgModSummaries' modGraphRaw
      , ms_hsc_src summary == HsBootFile
      ]
    loadNodes = Set.fromList (map mkNodeKey (mgModSummaries' loadGraph))
    refuseHome :: Module -> IO value
    refuseHome owner
      | pvWorldOnly variant = throwIO WorldCellCorrupt
      | otherwise = throwIO (CompletedModuleHomeMismatch owner)
    makeBootOwned phase owner = case phase of
      MakeModuleFrontend summary ->
        let current = mkNodeKey (ModuleNode [] summary)
            boot = NodeKey_Module (ModNodeKeyWithUid
              (GWIB (moduleName owner) IsBoot) (toUnitId (moduleUnit owner)))
        in ms_hsc_src summary == HsSrcFile
          && current `Set.member` loadNodes
          && current `Set.member` sourceDependents
          && owner `Set.member` sourceDependentOwners
          && boot `Set.member` plannedBootNodes
          && boot `Set.member` observedBootNodes
      CheckedModuleFrontend _ -> False
      AfterLoadBarrier -> False

    authoritativeHomesFor completed =
      let finalizedByName = Map.withoutKeys (Map.map finalizedHomeModInfo completed) acceptedNames
          memoByName = Map.fromList
            [ (moduleName owner, home)
            | (owner, home) <- Map.toAscList selectedLoadHomes
            , moduleName owner `Map.notMember` acceptedCandidates
            ]
      in Map.union finalizedByName memoByName

    -- Validates an authoritative cycle home (finalizedModulesRef or selectedLoadHomes),
    -- restores it into hsc_HPT when present (or at AfterLoadBarrier), and classifies
    -- it as PhaseInstalledOrdinaryHome, PhaseAvailableOrdinaryHome, or PhaseBootHome.
    restoreAuthoritativeHomeAndClassify phase (environment, accHomes) (name, home) = do
      let iface = hm_iface home
          owner = mi_module iface
          summaries = Map.findWithDefault [] owner ordinarySourceSummaries
          install selected = hscUpdateHPT
            (\table -> addToHpt table name selected) environment
      unless (name == moduleName owner && mi_hsc_src iface == HsSrcFile
          && moduleUnit owner == homeUnitAsUnit (hsc_home_unit environment)
          && (not (pvWorldOnly variant) || length summaries == 1))
        (refuseHome owner)
      case lookupHpt (hsc_HPT environment) name of
        Nothing -> case phase of
          AfterLoadBarrier ->
            pure (install home, Map.insert name (PhaseInstalledOrdinaryHome home) accHomes)
          MakeModuleFrontend _
            | owner `Set.member` sourceDependentOwners ->
                pure (environment, accHomes)
            | otherwise ->
                let cleanHome = home { hm_linkable = emptyHomeModInfoLinkable }
                in pure (environment, Map.insert name (PhaseAvailableOrdinaryHome cleanHome) accHomes)
          CheckedModuleFrontend _
            | owner `Set.member` sourceDependentOwners ->
                pure (environment, accHomes)
            | otherwise ->
                let cleanHome = home { hm_linkable = emptyHomeModInfoLinkable }
                in pure (environment, Map.insert name (PhaseAvailableOrdinaryHome cleanHome) accHomes)
        Just previous -> do
          unless (mi_module (hm_iface previous) == owner) (refuseHome owner)
          case mi_hsc_src (hm_iface previous) of
            HsBootFile
              | makeBootOwned phase owner
              , mi_iface_hash (mi_final_exts (hm_iface previous)) /= fingerprint0 ->
                  pure (environment, Map.insert name (PhaseBootHome previous) accHomes)
            HsSrcFile -> do
              unless (sameWorldCellHome previous home) (refuseHome owner)
              -- Custody restoration unconditionally preserves the incoming linkable.
              let incomingLinkable = hm_linkable previous
                  selected =
                    if owner `Set.member` sourceDependentOwners
                      then previous
                      else home { hm_linkable = incomingLinkable }
              pure (install selected, Map.insert name (PhaseInstalledOrdinaryHome selected) accHomes)
            _ -> refuseHome owner

    restoreAuthoritativeLoadHomes completed phase environment =
      fmap fst $
        foldM (restoreAuthoritativeHomeAndClassify phase) (environment, Map.empty)
          (Map.toAscList (authoritativeHomesFor completed))

    -- Issues PhaseHomeAuthority by populating phaModuleHomes ONLY from owner-validated
    -- homes (authoritativeHomesFor completed, Make-owned sourceDependentOwners, and
    -- post-load admittedExecutionHomesRef during CheckedModuleFrontend).
    -- Unrelated HPT entries are NEVER promoted into phaModuleHomes.
    issuePhaseHomeAuthority completed phase rawEnv = do
      let authoritative = authoritativeHomesFor completed
      -- 1. Validate and classify authoritativeHomesFor completed:
      (env1, homes1) <-
        foldM (restoreAuthoritativeHomeAndClassify phase) (rawEnv, Map.empty)
          (Map.toAscList authoritative)
      -- 2. Validate Make-owned sourceDependentOwners present in hsc_HPT that are
      --    not yet in authoritative (e.g. fresh modules in a SOURCE / .hs-boot SCC):
      let classifySourceDependent accHomes owner
            | Map.member (moduleName owner) authoritative = pure accHomes
            | otherwise =
                let name = moduleName owner
                in case lookupHpt (hsc_HPT env1) name of
                  Nothing -> pure accHomes
                  Just previous -> do
                    let prevIface = hm_iface previous
                        prevHash = mi_iface_hash (mi_final_exts prevIface)
                    unless (mi_module prevIface == owner
                        && moduleUnit owner == homeUnitAsUnit (hsc_home_unit env1))
                      (refuseHome owner)
                    case mi_hsc_src prevIface of
                      HsBootFile
                        | makeBootOwned phase owner && prevHash /= fingerprint0 ->
                            pure (Map.insert name (PhaseBootHome previous) accHomes)
                      HsSrcFile
                        | not (owner `Set.member` Map.keysSet acceptedCandidates)
                        , prevHash /= fingerprint0
                        , (case phase of MakeModuleFrontend _ -> True; _ -> False) ->
                            pure (Map.insert name (PhaseInstalledOrdinaryHome previous) accHomes)
                      _ -> refuseHome owner
      homes2 <- foldM classifySourceDependent homes1 (Set.toAscList sourceDependentOwners)
      -- 3. During CheckedModuleFrontend, validate and restore post-load admitted
      --    execution homes (pepAcceptedCandidates and executionOriginalModules):
      admittedExec <- readIORef admittedExecutionHomesRef
      let restoreAdmittedExec (curEnv, accHomes) (name, admittedHome) = do
            let iface = hm_iface admittedHome
                owner = mi_module iface
            unless (name == moduleName owner
                && mi_hsc_src iface == HsSrcFile
                && moduleUnit owner == homeUnitAsUnit (hsc_home_unit curEnv)
                && mi_iface_hash (mi_final_exts iface) /= fingerprint0)
              (refuseHome owner)
            selected <- case lookupHpt (hsc_HPT curEnv) name of
              Nothing -> pure admittedHome
              Just previous -> do
                unless (mi_module (hm_iface previous) == owner
                    && mi_hsc_src (hm_iface previous) == HsSrcFile
                    && sameWorldCellHome previous admittedHome)
                  (refuseHome owner)
                pure admittedHome { hm_linkable = hm_linkable previous }
            let nextEnv = hscUpdateHPT (\table -> addToHpt table name selected) curEnv
            pure (nextEnv, Map.insert name (PhaseInstalledOrdinaryHome selected) accHomes)
      (validatedEnv, validatedHomes) <- case phase of
        CheckedModuleFrontend _ ->
          foldM restoreAdmittedExec (env1, homes2) (Map.toAscList admittedExec)
        _ ->
          pure (env1, homes2)
      -- 4. Refuse any unowned HsBootFile / HsSigFile present in hsc_HPT;
      --    NEVER promote unowned HsSrcFile HPT entries into validatedHomes.
      forM_ (eltsHpt (hsc_HPT validatedEnv)) $ \present -> do
        let presentIface = hm_iface present
            presentName = moduleName (mi_module presentIface)
        when (Map.notMember presentName validatedHomes && mi_hsc_src presentIface /= HsSrcFile)
          (refuseHome (mi_module presentIface))
      let directOrdinaryImports = case phase of
            MakeModuleFrontend summary ->
              Set.fromList
                [ mkModule (homeUnitAsUnit (hsc_home_unit validatedEnv)) (unLoc imp)
                | (_, imp) <- ms_textual_imps summary
                ]
            CheckedModuleFrontend summary ->
              Set.fromList
                [ mkModule (homeUnitAsUnit (hsc_home_unit validatedEnv)) (unLoc imp)
                | (_, imp) <- ms_textual_imps summary
                ]
            AfterLoadBarrier -> Set.empty
      pure PhaseHomeAuthority
        { phaEnvironment = validatedEnv
        , phaModuleHomes = validatedHomes
        , phaDirectOrdinaryImports = directOrdinaryImports
        }

    -- Restores a broad HydratedExactInterfaces handle under PhaseHomeAuthority
    -- and threads the resulting environment and newly selected Category 1 homes
    -- forward via advancePhaseHomeAuthority.
    installPhaseSupportInterfaces authority hydrated = do
      rebound <- restoreHydratedInterfacePhase authority hydrated
      pure (advancePhaseHomeAuthority authority rebound, rebound)
```

And in `installPreparedInterface` (`GhcPipeline.hs:10033–10042`), custody installation of an accepted candidate's interface preserves any existing linkable on `lookupHpt (hsc_HPT environment) name` (`let existingLinkable = maybe emptyHomeModInfoLinkable hm_linkable (lookupHpt (hsc_HPT environment) (moduleName owner))` when `admittedCandidateLinkable` is `Nothing`, and only installs `Just linkable` when `admittedCandidateLinkable` explicitly carries the verified candidate linkable).

### 2.4 `afterLoadPhaseEnvironment` and `beforeModulePhaseEnvironment` Across All Regimes

#### A. `afterLoadPhaseEnvironment` (`AfterLoadBarrier` at `GhcPipeline.hs:6385–6414, 6723, 11021–11080`)
Runs immediately after `loadWithCache` inside `withCanonicalLoadHooks`, threading `PhaseHomeAuthority` across every step:
1. Captures `completed <- readIORef finalizedModulesRef` and issues `authority0 <- issuePhaseHomeAuthority completed AfterLoadBarrier rawPostLoadEnv`.
2. Branches on `pepRegime plan` to produce `authority1`:
   - `OrdinaryPhasePlan`: `authority1 = authority0`.
   - `ExactScopePhasePlan { esppScope, esppHydrated }`: runs `(authority1a, phaseHydrated) <- installPhaseSupportInterfaces authority0 esppHydrated`, projects `ScopeLexicalInputs` via `installLexicalInterfaces (phaEnvironment authority1a) phaseHydrated ...`, and advances `authority1 = advancePhaseAuthorityEnvironment authority1a envWithScopeLexical`.
   - `WorldPhasePlan { .. }`: threads `authority0` through `restoreWorldCellPrefixHomesForPhase`, `restoreWorldImportBasisForPhase installPhaseSupportInterfaces` (over the full ordinary source graph), and `restoreWorldCellOperandForPhase installPhaseSupportInterfaces` to produce `authority1`.
   - `SessionPhasePlan { .. }` (`GhcPipeline.hs:11021–11080`):
     - Restores `hsc_mod_graph = modGraphRaw` (when `isNothing sppSelectedExact`) on `phaEnvironment authority0`.
     - When `not (null (executionOriginalModules sppExecutionPlan))`:
       - Attaches bytecode linkables (`attachBcoLinkables (executionBytecode sppExecutionPlan)` at `11034–11050`),
       - Installs `hscCompileCoreExprHook = Just link` using `executionLinkGraph sppExecutionPlan` (`11053–11064`),
       - Compiles `executionFreshProviders sppExecutionPlan` via `compileOne'` with `HomeModLinkable (Just bco) Nothing` (`11067–11080`) and installs their `HomeModInfo`s into `hsc_HPT`.
3. Re-reads `completedAfterProviders <- readIORef finalizedModulesRef`, runs `restoreAuthoritativeLoadHomes completedAfterProviders AfterLoadBarrier (phaEnvironment authority1)` (which unconditionally preserves the newly attached bytecode linkables on present homes), and for each `(name, admitted) <- Map.toAscList (pepAcceptedCandidates plan)` verifies `CandidateLoadForExecution` linkables and runs `installPreparedInterface` (`GhcPipeline.hs:6385–6414`).
4. Records the post-load admitted execution homes (`pepAcceptedCandidates` installed by `installPreparedInterface` and `executionOriginalModules` whose bytecode was attached by `attachBcoLinkables`) in `admittedExecutionHomesRef` so subsequent `CheckedModuleFrontend` phases validate them as owner-admitted homes.

#### B. `beforeModulePhaseEnvironment` (`MakeModuleFrontend` at `GhcPipeline.hs:6487, 6716` and `CheckedModuleFrontend` at `7131, 7210, 7548`)
Given `phaseCtor :: ModSummary -> LoadHomeRestorePhase` and `summary :: ModSummary`:
1. Captures `completed <- readIORef finalizedModulesRef`, sets `restorationPhase = phaseCtor summary`, and issues `authority0 <- issuePhaseHomeAuthority completed restorationPhase rawEnv` **before** any support hydration runs.
2. Constructs the internal phase-product lookup (`GhcPipeline.hs:6591–6595`):
   ```haskell
   let lookupCurrentPhaseHome phaseEnv owner = do
         product' <- Map.lookup (moduleName owner) completed
           <|> Map.lookup (moduleName owner) memoPhaseProducts
         home <- lookupHpt (hsc_HPT phaseEnv) (moduleName owner)
         guard (mi_module (hm_iface home) == owner)
         pure (product', home)
   ```
3. Branches on `pepRegime plan`:
   - **`OrdinaryPhasePlan`**: returns `phaEnvironment authority0`.
   - **`ExactScopePhasePlan { esppScope, esppHydrated }`**: runs `(authority1, phaseHydrated) <- installPhaseSupportInterfaces authority0 esppHydrated`, runs `env2 <- installLexicalInterfaces (phaEnvironment authority1) phaseHydrated (ScopeLexicalInputs ...)`, and returns `phaEnvironment (advancePhaseAuthorityEnvironment authority1 env2)`.
   - **`SessionPhasePlan { .. }` (`GhcPipeline.hs:11101–11155`, `R6-ASTRA-01`)**:
     - When `mkNodeKey (ModuleNode [] summary) `Set.notMember` sppDeferredMods`, returns `phaEnvironment authority0`.
     - Otherwise, reads `injected <- readIORef sppInjectedRef`, computes `directImports = sourceImportOwners summary`, and selects `needed = [ valueModule | valueModule <- ssValIfaces sppSessionScope, let modName = renderSessionModule valueModule, mkModule (homeUnitAsUnit (hsc_home_unit (phaEnvironment authority0))) modName `Set.member` directImports, modName `Set.notMember` injected ]`.
     - If `null needed`, returns `phaEnvironment authority0` (preserving all accumulated `Lib.G<g>` homes, `SOURCE` reties, Make-owned transient `HsBootFile` homes, and bytecode linkables).
     - If `not (null needed)`, preserves the two distinct real acquisition paths in `GhcPipeline.hs:11120–11149` so each value interface is allocated **exactly once**:
       1. **Checked exact branch (`Just admitted <- sppSelectedExact, scopePurpose admitted /= NoCheckedPurpose` at `GhcPipeline.hs:11121–11133`)**:
          - Selects `wanted = map (moduleNameString . renderSessionModule) needed` and `artifacts = [value | value <- scopeValueInterfaces admitted, exactModule value `elem` wanted]` (requiring `length artifacts == length needed`).
          - Reads `closure' <- readIORef sppVerifiedClosureRef >>= maybe (ioError (userError "checked value injection lacks its verified closure")) pure`.
          - Selects `selected <- either throwIO pure (selectCapturedInterfaceInputs closure' artifacts)`.
          - Hydrates `selected` **once** under `authority0`:
            `hydrated <- hydrateInterfaceInputsForPhase authority0 selected`
            (which pre-installs any selected Category 1 dependency homes into `initial`, typechecks `DecodedCheckedValueInterface` in `hydrateOriginalInterfaces`, and captures the single `SessionHomeInterface` allocation per value module via `captureHydratedSessionInterface` without decoding a second time).
          - Advances `authority1 = advancePhaseHomeAuthority authority0 hydrated`.
          - Installs the checked lexical view:
            `installed <- installLexicalInterfaces interfaceViews hydrated (CheckedValueLexicalInputs observation modGraphRaw artifacts) >>= either fail pure`
          - Advances `authority2 = advancePhaseAuthorityEnvironment authority1 (installedLexicalEnvironment installed)`, updates `sppInjectedRef` and `sppInjectMsRef`, and returns `phaEnvironment authority2`. **Never calls `injectSessionScopeWithCaptures`.**
       2. **Legacy Session branch (`_` at `GhcPipeline.hs:11134–11149`)**:
          - Selectively injects `needed` values **once, first** onto `phaEnvironment authority0`:
            `(injectedEnv, captured) <- injectSessionScopeWithCaptures (sppSessionScope { ssValIfaces = needed }) (phaEnvironment authority0)`
            (which decodes and installs each `needed` value module's `HomeModInfo` once and returns `captured :: [CapturedSessionInterface]` holding those exact allocations).
          - Updates the authority's environment to `injectedEnv`:
            `let authorityAfterInject = authority0 { phaEnvironment = injectedEnv }`
          - Selects phase interface inputs from `captured` and `prior <- readIORef sppInjectedInterfacesRef`:
            `(rows, products) <- either throwIO pure (selectPhaseInterfaceInputs (phaEnvironment authorityAfterInject) lookupCurrentPhaseHome prior captured)`
          - Retains completed module interfaces for `products`:
            `actualProducts <- forM products $ \(product', home) -> retainCompletedModuleInterface (phaEnvironment authorityAfterInject) product' home`
          - Builds the captured interface closure:
            `inputs <- captureCompletedInterfaceInputs (phaEnvironment authorityAfterInject) emptyHydratedInterfaceClosure rows actualProducts`
          - Validates and retains the installed interface inputs under `authorityAfterInject`:
            `owner <- retainInstalledInterfaceInputsForPhase authorityAfterInject inputs`
            (which verifies via `makeStableName` in `IO` that each `SessionHomeInterface capture` in `inputs` matches the exact `HomeModInfo` installed by `injectSessionScopeWithCaptures` in `phaEnvironment authorityAfterInject`, and installs any Category 1 `actualProducts` homes into `hsc_HPT`).
          - Advances `authority1 = advancePhaseHomeAuthority authorityAfterInject owner`.
          - Installs the lexical view:
            `installed <- installLexicalInterfaces interfaceViews owner (CheckedValueLexicalInputs observation modGraphRaw (map (fst . sessionInterfaceRow) captured)) >>= either fail pure`
          - Appends `captured` to `sppInjectedInterfacesRef`, advances `authority2 = advancePhaseAuthorityEnvironment authority1 (installedLexicalEnvironment installed)`, updates `sppInjectedRef` and `sppInjectMsRef`, and returns `phaEnvironment authority2`.
   - **`WorldPhasePlan { .. }`** (detailed in `§2.5` below).

### 2.5 Unified Cold and Warm Target Demand & Linear Authority Threading (`WorldPhasePlan` in `beforeModulePhaseEnvironment`)

For `WorldPhasePlan`, every transition threads `PhaseHomeAuthority` linearly without resetting to an earlier `phaEnvironment` or `baseAuthority'`:
1. **Base module support selection (`authority0 -> authority1 -> authority2 -> baseAuthority`)**:
   - Restores `wppPrefix` onto `authority0`:
     ```haskell
     authority1 <- case wppPrefix of
       Nothing -> do
         env1 <- installLexicalInterfaces (phaEnvironment authority0) wppImportHydrated
           (CompletedPrefixLexicalInputs wppPrefixImports lexicalGraph)
         pure (advancePhaseAuthorityEnvironment authority0 env1)
       Just prefix ->
         restoreWorldCellPrefixForPhase authority0 prefix summary
     ```
   - Restores `wppImportHydrated` and `wppCompletedBasis` onto `authority1` via `restoreWorldImportBasisForPhase`:
     ```haskell
     (authority2, phaseImportHydrated) <-
       restoreWorldImportBasisForPhase installPhaseSupportInterfaces
         authority1 wppCompletedBasis wppImportHydrated lexicalGraph
     ```
   - Restores `wppOperand` onto `authority2` via `restoreWorldCellOperandForPhase`:
     ```haskell
     (baseAuthority, phaseOperand) <-
       restoreWorldCellOperandForPhase installPhaseSupportInterfaces
         authority2 wppOperand lexicalGraph
     ```
   - If `ms_mod_name summary /= wtdpTargetModule wppTargetDemand || ms_hsc_src summary /= HsSrcFile`, installs `wppBasePolicy` (`installRetainedUnfoldingsPlugin wppBasePolicy (phaEnvironment baseAuthority)`) and returns that environment.
2. **Target module (`ms_mod_name summary == wtdpTargetModule wppTargetDemand && ms_hsc_src summary == HsSrcFile`) — Unified 3-Step Cold/Warm Pipeline**:
   - **Step 1 — Acquire (Cold) or Reuse (Warm) `(acquiredAuthority, acquired)`**:
     - Reads `existingAcquired <- readIORef (wtdpAcquiredRef wppTargetDemand)`:
       - **Cold (`Nothing`)**:
         - Runs `(acquiredAuthority, acquired) <- acquireWorldTargetInputs baseAuthority phaseOperand wppTargetDemand`, which threads `baseAuthority` through every hydration and retention step:
           - Under `WorldTargetEmptyNameDemand` (`WorldCellNameSource` at `GhcPipeline.hs:3248–3258`): resolves `annotations <- resolveNativeAnnotations (phaEnvironment baseAuthority) Nothing Nothing`, writes `Just annotations` to `wtdpNativeAnnotationsRef`, hydrates empty `capturedInterfaceInputs []` via `hydrated <- hydrateInterfaceInputsForPhase baseAuthority (capturedInterfaceInputs [])`, advances `authorityAfter = advancePhaseHomeAuthority baseAuthority hydrated`, and returns `(authorityAfter, AcquiredWorldTargetInputs [] 0 [] hydrated [])`.
           - Under `WorldTargetFullDemand` (`WorldCellSource` / `WorldObservationSource` at `GhcPipeline.hs:3264–3299`): resolves `annotations <- resolveNativeAnnotations (phaEnvironment baseAuthority) ...`, refines declaration imports (`refineDeclarationImports`), annotates/projects `refinedDemand`, runs `acquireWorldCellInputs` (lines `4003–4069` of `resolveWorldCellInputs` **without** line `4070` `hydrateCompletedValueAliases`, threading `baseAuthority -> hydrateAuthority = advancePhaseHomeAuthority baseAuthority hydrated -> retainAuthority = advancePhaseHomeAuthority hydrateAuthority hydratedOwner`), writes `Just annotations` to `wtdpNativeAnnotationsRef`, and returns `(retainAuthority, AcquiredWorldTargetInputs inputs consumer (Map.elems allTypes) hydratedOwner captures)`.
         - Writes `Just acquired` to `wtdpAcquiredRef`.
       - **Warm (`Just acquired`)**:
         - Emits `world.cell.demand_rehydrations` and sets `acquiredAuthority = baseAuthority`.
   - **Step 2 — Select Target Support Homes, Install Target Lexical Graph, and Bind Settled Phase (Shared by Cold and Warm, starting from `acquiredAuthority`)**:
     - Restores `awtiHydratedInterfaces acquired` onto `acquiredAuthority` (which on the cold path is a fast-path idempotent selection over `retainAuthority`, and on the warm path restores `awtiHydratedInterfaces acquired` onto the current phase's `baseAuthority`):
       ```haskell
       (targetAuthority, phaseTargetHydrated) <- installPhaseSupportInterfaces
         acquiredAuthority (awtiHydratedInterfaces acquired)
       ```
     - Installs target `CheckedValueLexicalInputs` for `maybeToList (worldCellOperandInterface <$> phaseOperand) ++ [artifact | (_, _, artifact) <- worldDemandAliasRequests (awtiDemandBindings acquired)]` onto `phaEnvironment targetAuthority` (using `phaseTargetHydrated` and preserving the full ordinary source graph in `ExactLexicalInputs`) to produce `settledTargetEnv`, and advances `settledAuthority = advancePhaseAuthorityEnvironment targetAuthority settledTargetEnv`.
     - Rebinds `phaseTargetHydrated` to `phaEnvironment settledAuthority` via `Tidepool.ExactHydration.bindHydratedInterfacePhase`:
       ```haskell
       settledHydrated <- bindHydratedInterfacePhase
         phaseTargetHydrated (phaEnvironment settledAuthority)
       ```
   - **Step 3 — Post-Selection Alias Resolution & Generation-Consistency Verification (Shared by Cold and Warm)**:
     - Resolves `CompletedValueAliases` against `settledHydrated` (where `hydratedInterfaceProduct` runs its authenticated alias-selection checks and returns `(VerifiedExactInterface, selectedHome)` from `heiPhaseHomes`), constructs `resolved :: WorldCellResolvedInputs`, and verifies generation consistency across `awtiDemandBindings acquired` (`GhcPipeline.hs:3974–3976, 4071–4074`):
       ```haskell
       aliases <- hydrateCompletedValueAliases
         (worldDemandAliasRequests (awtiDemandBindings acquired))
         settledHydrated
         >>= either reject pure
       let resolved = WorldCellResolvedInputs
             { wcriDemandBindings = awtiDemandBindings acquired
             , wcriConsumerOffset = awtiConsumerOffset acquired
             , wcriTypeClosure = awtiTypeClosure acquired
             , wcriHydratedInterfaces = settledHydrated
             , wcriSessionCaptures = awtiSessionCaptures acquired
             , wcriCompletedValueAliases = aliases
             }
           generations = worldResolvedGenerations resolved
       unless (all (\(_, binding) ->
           Map.lookup (worldDemandSymbol binding) generations
             == Just (worldDemandGeneration binding))
         (awtiDemandBindings acquired))
         (throwIO WorldCellCorrupt)
       writeIORef (wtdpResolvedRef wppTargetDemand) (Just resolved)
       ```
     - Installs the extended `RetainedContext` unfolding policy (`installRetainedUnfoldingsPlugin (policyFor resolved) (phaEnvironment settledAuthority)`) and returns the ready target phase environment.

### 2.6 `finalizeCycleResultEnvironment` (Replacing `cpFinalEnv` at `GhcPipeline.hs:3413, 4449, 5499, 6360–6362, 7388, 7698, 7873, 7878, 11159`)

After the compile loop and `includeTypedSession` complete in `runCompileCycle`:
1. **Regime-specific result environment settlement**:
   - **`OrdinaryResultPlan` / `ExactScopeResultPlan`**: keeps the post-loop environment.
   - **`WorldResultPlan`**: reads `wtdpResolvedRef`, restores the target's `HomeModInfo` alongside `wppImportHydrated` and `wcriHydratedInterfaces` via `selectPhaseSupportHomes` (preserving incoming linkables), and clears `hsc_targets = []`.
   - **`SessionResultPlan` (`GhcPipeline.hs:11159–11185`)**: restores `hscUpdateFlags canonicalizeDFlags env { hsc_hooks = originalHooks }` (`11169`) from the pre-load session, captures completed `FinalizedModule` / `HomeModInfo` products across `deferredNames ++ loadedNames`, and prunes unplanned non-session homes from `hsc_HPT`.
2. **Unconditional `originalMetaHook` restoration for both Prepared and Checked results (`GhcPipeline.hs:5499, 6360–6362, 7698, 7873, 7878`)**:
   - Preserves `originalMetaHook = runMetaHook (hsc_hooks hsc_env0)` at cycle entry (`5499`) and applies `restoreMetaHook final = final { hsc_hooks = (hsc_hooks final) { runMetaHook = originalMetaHook } }` (`6360–6362`) to `finalEnv` before constructing **both** `PipelineResult` (`Prepared` at `7698`) and `CheckedEnvironmentResult` (`Checked` at `7873, 7878`).

---

## 3. Single Owner for Source Provenance & Validated Basis Completion (`ARGON-W1-22`)

### 3.1 Keep Basis Discovery, Validation, and Projection in `Tidepool.GhcPipeline`

`WorldImportStageInputs` (`PendingWorldPhysicalSource`) and `WorldImportBasis` (`ValidatedSourceModule`, `worldImportValidatedSources :: Maybe ValidatedOriginalSources`) remain in `Tidepool.GhcPipeline` (`GhcPipeline.hs:1464–1764`). `readWorldSourceInputs` and `WorldSourceClosureEntry` in `Tidepool.ExactScope` (`ExactScope.hs:2469–2474, 2737–2798`) are deleted.

### 3.2 Initial Admission, Bootstrap Discovery Hint vs. Authority, and Post-Downsweep Completion

1. **Initial pre-downsweep admission (`readWorldImportBasis` + `qualifyWorldImportSources` at `GhcPipeline.hs:1464–1653, 3200–3214`)**:
   - `readWorldImportBasis` seeds `roots = Set.unions [lexicalRoots, headerSourceRoots, quoteRoots]`, where `headerSourceRoots` adds non-authored home imports `(name, raw, NotBoot)` from `moduleImportRequests parsed` that satisfy `worldHasSelectedPrimary facts key`.
   - Missing canonical evidence in `sourceImports` (`GhcPipeline.hs:1523–1540`) remains an immediate refusal (`WorldInputsCorrupt` / `ExecutionSourceUnsupported`).
   - Physical backing is checked via `findImportedModule sourceEnvironment` under captured search roots (`1545–1554`) and validated through `qualifyWorldImportSources` (`validateCanonicalSourceInputs`) to produce `initialBasis :: WorldImportBasis`.
2. **Bootstrap downsweep discovery hint vs. module authority (`pvDownsweepExcludes` at `GhcPipeline.hs:3316–3321, 4931–4950, 5558`)**:
   - Why does `pvDownsweepExcludes` need a discovery hint for selected materialized physical modules before `depanalSourceModules` (`GhcPipeline.hs:5558`) runs?
     - If a fresh module `F.hs` on disk imports a selected physical module `P.hs` (`GraphDemandedSourceCandidate`, not in the target header's `initialBasis`), and `P.hs` imports a source-less `SourceOriginal` child `C` (also not in `initialBasis`), letting `depanalSourceModules` summarize `P.hs` during the initial fresh-module downsweep (`5558`) would fail on `import C` inside `P.hs` before `completeWorldImportBasis` has loaded `P`'s `TYPE` closure (`C`).
   - **Discovery hint (not authority)**:
     - `WorldMaterialization` (`GhcPipeline.hs:1975, 2476`) holds `worldMaterializedNames :: Map ModuleName WorldHomeSource` (a path-derived index of workspace files).
     - Filtering `Map.keys worldMaterializedNames` by `worldHasSelectedPrimary facts (unitString home, moduleNameString modName)` yields `selectedMaterializedHints :: [ModuleName]`.
     - Fresh uncompiled workspace `.hs` files have `worldHasSelectedPrimary == False`, so they are **never** in `selectedMaterializedHints` and are summarized normally by `depanalSourceModules` (`5558`).
     - Passing `selectedMaterializedHints` in `pvDownsweepExcludes` stops the initial fresh-module downsweep at `import P` in `F.hs` (recording `P` in `ms_textual_imps` of `F.hs` in `modGraphDownsweep`).
     - Being in `selectedMaterializedHints` grants **zero module or lexical authority**: in `completeWorldImportBasis` (immediately after `modGraphRaw` at `GhcPipeline.hs:5595`), `P` must still pass exact Finder ownership (`findImportedModule sourceEnvironment` resolving to the exact home `Module` and `ml_hs_file`), canonical `SourceOriginal` validation (`readWorldTypeInputs` + `sourceImports`), and byte/import/package source validation (`qualifyWorldImportSources` / `validateCanonicalSourceInputs`).
     - In `unsealedSourceInputs` (`GhcPipeline.hs:4931–4950`), `selectedMaterializedHints` is not treated as an unsealed transient value exclusion, preserving `WorldHeldSourceMemo` reuse.
3. **Post-downsweep validated completion (`completeWorldImportBasis` in `Tidepool.GhcPipeline`)**:
   - Runs immediately after `modGraphRaw` (`GhcPipeline.hs:5595`, before `unsealedInputs` at `5657` and `sourceOrder` at `5952`):
     - Collects home import keys `graphRoots` from `modGraphRaw` (`ms_textual_imps` and `ms_srcimps` of fresh summaries).
     - Filters for keys with `worldHasSelectedPrimary facts key` not yet in `worldImportTypeInputs initialBasis`.
     - If none exist, returns `(initialBasis, initialHydrated)` unchanged.
     - Otherwise, loads their `TYPE` closures via `readWorldTypeInputs`, merges via `mergeWorldTypeInputs`, classifies newly discovered physical modules via `findImportedModule sourceEnvironment` as `PhysicalWorldImportCandidate GraphDemandedSourceCandidate ... PendingWorldPhysicalSource` and their source-less children as `AdmittedSourcelessOriginal`, preserves any already-established `AdmittedSourcelessOriginal` entry from `initialBasis` without switching backing (`WorldImportBasis.hs:93–108` promotion lattice), runs `qualifyWorldImportSources` (`validateCanonicalSourceInputs`) on the staged basis, and hydrates the newly added entries into `accumulated`.
4. **Outer `WorldInputsFailure -> WorldCellRefusal` boundary (`ARGON-BA-01`, `GhcPipeline.hs:3190–3215, 5568, 10459–10520`)**:
   - Wrap the full `runHeldWorldSource` and `withHeldWorldSourceRefusal` scope (including `worldCellPrefixLexicalOwners`, `qualifyWorldImportSources`, `completeWorldImportBasis`, and `runCompileCycle`) in `importFailure :: WorldInputsFailure -> IO value`, translating `WorldInputsUnavailable -> WorldCellUnavailable` and `WorldInputsCorrupt -> WorldCellCorrupt` so no uncaught `WorldInputsFailure` escapes to `prepareWorldCell` or `handleWorldObservationFailure`.

### 3.3 Replacing `readWorldSourceInputs` in `captureHeldWorldSourceSelection` (`GhcPipeline.hs:10474–10562`)

With `completedBasis` already holding `worldImportTypeInputs completedBasis`, `worldImportCandidates completedBasis`, and `worldImportValidatedSources completedBasis`:
- `captureHeldWorldSourceSelection` (`GhcPipeline.hs:10474–10562`) no longer calls `readWorldSourceInputs` (`ExactScope.hs:2737`).
- Instead, it takes `typeEntries = worldImportTypeInputs completedBasis` and extracts `proofs` exclusively from `PhysicalWorldImportCandidate _ _ proof _ _` entries in `worldImportCandidates completedBasis` that belong to `demanded`.
- When `validateCanonicalSourceInputs inputs (Just driverRoot) graph (Set.toAscList demanded)` runs on `sourceGraph` to record incoming `dependencyResolutions` from `driverRoot` and fresh modules into `demanded`, `proofs` contains only validated physical modules (`{Tidepool.Effects.Core}`), and all 9 source-less children of `Tidepool.Effects.Core` remain in `excluded = inputArtifacts Set.\\ proofs` with virtual `.hi` Finder locations.

### 3.4 Projector Refusal of Unauthorized Source-Less Visibility While Preserving Reached Closure (`projectWorldImportBasis` at `GhcPipeline.hs:1661–1736`)

Because `pvDownsweepExcludes` (`GhcPipeline.hs:3317`) already contains every module in `worldImportEntries` (including implementation-only `TYPE` dependencies, `quoteRoots`, transitive `TYPE` dependencies of `lexicalRoots`, and `PhysicalParentClosureCandidate` source-less children of physical parents), `depanalSourceModules` skips those module names without reporting a missing file if `Target` (`AuthoredCurrent`) or a fresh module `F.hs` imports one of them.

At the same time, an admitted physical parent `P` whose authenticated import closure brings a source-less child `C` (`PhysicalParentClosureCandidate`) into the selected lexical closure `reached` (`F -> P -> C`) already authorizes `F` to import `C` (`F -> P -> C` plus `F -> C`), whereas `F -> C` alone (with no reached parent `P`) must be refused.

Therefore, `readWorldImportBasis` and `projectWorldImportBasis` enforce visibility as follows:
1. **`AuthoredCurrent` source-less import on `Target` (`GhcPipeline.hs:1556–1567, 3291–3296`)**:
   - Any `AuthoredSourceImport` or `IsBoot` import on `Target` that resolves to a module in `entries` without physical source on disk is immediately refused with `WorldInputsFailure WorldInputsUnavailable "current source import lacks captured source"`.
   - In `generatedScaffoldImportAuthority` (`GhcPipeline.hs:3291–3296`), `authored` on `Target` only admits home imports that are actual physical source summaries in `sourceGraph`, `CompletedPrefixLexicalInputs`, or `CheckedValueLexicalInputs` (`operand`)—never arbitrary source-less modules merely because they appear in `pvDownsweepExcludes`.
2. **Reached-closure refusal for fresh modules in `actual :: ModuleGraph` (`projectWorldImportBasis` at `GhcPipeline.hs:1661–1705`)**:
   - `seed` in `projectWorldImportBasis` (`GhcPipeline.hs:1675–1681`) remains **unchanged**:
     - `AdmittedDeclarationFacade _ _ -> True`
     - `AdmittedSourcelessOriginal DirectLexicalImportRoot _ _ _ -> True`
     - `AdmittedSourcelessOriginal RecipeOrLexicalClosureCandidate _ _ _ -> isJust actual && key `Set.member` graphRoots`
     - `AdmittedSourcelessOriginal PhysicalParentClosureCandidate _ _ _ -> False` (so `C` can **never** independently seed traversal)
     - `PhysicalWorldImportCandidate DirectHeaderSourceRoot _ _ _ _ -> True`
     - `PhysicalWorldImportCandidate ImplicitRecipeSourceRoot _ _ _ _ -> isJust actual && key `Set.member` graphRoots`
     - `PhysicalWorldImportCandidate GraphDemandedSourceCandidate _ _ _ _ -> isJust actual && key `Set.member` graphRoots`
   - `reached <- visit Set.empty [owner | (owner, candidate) <- Map.toAscList candidates, seed owner candidate]` (`GhcPipeline.hs:1699`) computes the reached lexical closure from those legitimate roots along authenticated parent edges (`AdmittedSourcelessOriginal` edges and `PhysicalWorldImportCandidate` edges; `AdmittedDeclarationFacade` does not traverse its implementation `TYPE` dependencies).
   - Then, when `actual` is `Just graph`, for every home import `key` in `graphRoots` (from fresh `HsSrcFile` summaries in `graph` that are not themselves `PhysicalWorldImportCandidate`s):
     - If `key `Map.member` worldImportTypeInputs basis && key `Set.notMember` reached`:
       `projectWorldImportBasis (Just graph) basis` **returns `Left ("unauthorized source-less home import: " ++ fst key ++ ":" ++ snd key)`** (`WorldCellCorrupt` / refusal).
   - **Why `key `Map.member` worldImportTypeInputs basis && key `Set.notMember` reached` is exact**:
     - **Unrooted `F -> C` alone** (where `C` is `PhysicalParentClosureCandidate` or an implementation-only `TYPE` dependency behind a declaration facade): `C` cannot seed `visit` (`seed C == False`), and no physical parent `P` was demanded to reach `C`, so `C `Set.notMember` reached` -> **refused**.
     - **Admitted `F -> P -> C` plus `F -> C`** (where `F` imports admitted physical parent `P` and `C`, and `P`'s authenticated import closure reaches `C`): `P` is in `graphRoots` (`seed P == True`), `visit` traverses `P -> C` and places both `P` and `C` in `reached`, so `C `Set.member` reached` -> **admitted**.

---

## 4. Deletion Manifest & Module Boundary (`ARGON-W1-23`)

| Symbol | Location (`90d1e84d41`) | Disposition |
|---|---|---|
| `CompilePlan` (`cpLoadGraph`, `cpAfterLoad`, `cpSummaries`, `cpKeepPrivateResult`, `cpResultBinders`, `cpBeforeModule`, `cpBeforeMerge`, `cpInjectedSessionInterfaces`, `cpCheckedValueImports`, `cpFinalEnv`) | `Tidepool.GhcPipeline` (`lines 4611–4641`) | **Delete**; replaced by closed `PhaseEnvironmentPlan` (`§2.2`) |
| `ModulePhaseInputs` & `phaseCanonicalAdmissions` | `Tidepool.GhcPipeline` (`lines 4571–4576`) | **Delete**; `beforeModulePhaseEnvironment` owns `lookupCurrentPhaseHome` internally (`§2.4`) |
| `wppResolveTargetInputs` & `withoutTransientBootHomes` | Proposed callbacks/helpers in earlier notes | **Reject / Do not introduce**; replaced by `PhaseHomeAuthority` + `WorldTargetDemandPlan` + `AcquiredWorldTargetInputs` -> `WorldCellResolvedInputs` (`§2.2`, `§2.5`) |
| `hydrateWorldCellResolvedInputs` | `Tidepool.GhcPipeline` (`lines 3992–3999`) | **Delete**; warm path reuses `AcquiredWorldTargetInputs`, runs `installPhaseSupportInterfaces` + `bindHydratedInterfacePhase`, and resolves aliases post-settlement (`§2.5`) |
| `readWorldSourceInputs` & `WorldSourceClosureEntry` | `Tidepool.ExactScope` (`lines 2469–2474, 2737–2798`) | **Delete**; `captureHeldWorldSourceSelection` derives `typeEntries` and physical `proofs` from `completedBasis` (`§3.3`) |
| `installLexicalInterfaces` | `Tidepool.GhcPipeline` (`lines 1310–1355`) | **Keep** as internal helper invoked by `afterLoadPhaseEnvironment` and `beforeModulePhaseEnvironment` |
| `installExactFinderLocations` | `Tidepool.ExactHydration` (`lines 2043–2077`) | **Keep** as low-level Finder helper |
| `PhaseHomeAuthority`, `advancePhaseHomeAuthority`, `advancePhaseAuthorityEnvironment`, `hydrateInterfaceInputsForPhase`, `hydrateInterfaceInputsWithPriorForPhase`, `retainInstalledInterfaceInputsForPhase`, `restoreHydratedInterfacePhase`, & `bindHydratedInterfacePhase` | `Tidepool.ExactHydration` (new, at `lines 1689–1850`) | **Add** as explicit owner-validated phase-selection authority, linear transition updater, pre-knot phase-home selector, and 3-field `HydratedExactInterfaces` (`heiEnvironment`, `heiClosure`, `heiPhaseHomes`) owner (`§2.2`) |

---

## 5. Three-Part Discriminating Acceptance Gate (`ARGON-W1-24`)

1. **Gate 1 — Mixed-Input World Bash Matrix (`RequestInputsTest.hs:2598, 2750, 3126–3315`, `R6-ASTRA-02`)**:
   - `swarm-build just test-native //bridge/haskell:source_boot_product_reuse_test --pattern 'World Bash selected inputs survive mixed disk sources'`
   - `swarm-build just test-native //bridge/haskell:source_boot_product_reuse_test --pattern 'World carried literal Bash keeps its original quoter without source'`
   - `swarm-build just test-native //bridge/haskell:source_boot_product_reuse_test --pattern 'exact bash metadata'`
   - Proves all 16 internal variants of `worldBashMixedSourceMatrixTest` pass (including `selected-Text` cold/warm, `local-shadowed-quoter` through `Tidepool.Effects.Core`'s 9 source-less children, `fresh-helper-carried-quoter`, and `mixed-everything` cold/warm, plus compositional `CompletedWorldImportAdmission` / `SelectedOriginalSources` / `RetainedCore` receipt checks, paired reached-closure vs. unrooted `F -> C` source-less import controls admitting `F -> P -> C` + `F -> C` while refusing unrooted `F -> C`, and the `R6-ASTRA-02` absent-home support-hydration check verifying that an admitted ordinary home `PhaseAvailableOrdinaryHome present` absent from the incoming frontend `hsc_HPT` is installed into `hsc_HPT` before `hydrateOriginalInterfaces` ties `fixIO` knots so a dependent interface's unfolding resolves through the returned phase handle).
2. **Gate 2 — Multi-Module `SOURCE` / `.hs-boot` Controls (`Main.hs:101, 108, 109, 133`; `SourceBootCases.hs:1661, 2002, 2317, 5817`)**:
   - `swarm-build just test-native //bridge/haskell:source_boot_product_reuse_test --pattern 'lazy SOURCE backedge follows the current target after END'`
   - `swarm-build just test-native //bridge/haskell:source_boot_product_reuse_test --pattern 'candidate deferral reties selected SOURCE memo backedge'`
   - `swarm-build just test-native //bridge/haskell:source_boot_product_reuse_test --pattern 'candidate deferral reties acyclic transitive SOURCE memo backedges'`
   - `swarm-build just test-native //bridge/haskell:source_boot_product_reuse_test --pattern 'two-boot warm targets preserve ordinary memo homes'`
   - Including the strict-first negative mutation control on `"two-boot warm targets preserve ordinary memo homes"` (`Main.hs:133`).
3. **Gate 3 — Registered Session & ExactScope Consumer Controls (`bridge/haskell/test-source-boot/Main.hs:75, 82, 115, 116, 124, 125, 126, 139`, `R6-ASTRA-01`)**:
   - `swarm-build just test-native //bridge/haskell:source_boot_product_reuse_test --pattern 'snapshot executable hook'`
   - `swarm-build just test-native //bridge/haskell:source_boot_product_reuse_test --pattern 'post-load provider frontend once'`
   - `swarm-build just test-native //bridge/haskell:source_boot_product_reuse_test --pattern 'retained execution TH counter'`
   - `swarm-build just test-native //bridge/haskell:source_boot_product_reuse_test --pattern 'exact reexport quoter'`
   - `swarm-build just test-native //bridge/haskell:source_boot_product_reuse_test --pattern 'exact checked value execution'`
   - `swarm-build just test-native //bridge/haskell:source_boot_product_reuse_test --pattern 'exact to ordinary transition'`
   - `swarm-build just test-native //bridge/haskell:source_boot_product_reuse_test --pattern 'checked value imports'`
   - `swarm-build just test-native //bridge/haskell:source_boot_product_reuse_test --pattern 'exact legacy value isolation'`
   - Verifies that both the checked exact Session value path (`hydrateInterfaceInputsForPhase` -> `captureHydratedSessionInterface` without `injectSessionScopeWithCaptures`) and the legacy Session value path (`injectSessionScopeWithCaptures` -> `retainInstalledInterfaceInputsForPhase` with `makeStableName` allocation-identity verification) allocate each value interface once and preserve `StableName` identity between the installed `hsc_HPT` home and `capturedSessionCompilerProduct`.
