# Task 1.3 — Authenticated literal Bash closure on both sides

Status: In progress, Wave 1; unmerged. `A3-03` and `A4-02` producer/World handoff and provenance-aware support observation specified in
[Argon round 3](../../reviews/argon/round-3-response.md) and [Argon round 4](../../reviews/argon/round-4-response.md)
(responding to [Astra round 3](../../reviews/astra/round-3-handover.md) and [Astra round 4](../../reviews/astra/round-4-reconciliation.md)).
`ARGON-R4-05` is retracted (`canonicalViews` and `selectedLoadHomes` already install canonical HPT interfaces upstream).
Parent: [Epic 1](../EPIC.md). Coordinates with 1.2 on GhcPipeline.
Existing paused consumer-only WIP is not a solution.

## Owned paths and source anchors

`bridge/haskell/src/Tidepool/BashQuote.hs:40–119`;
`GhcPipeline.hs:1442–1595, 7238–7300`;
`tidepool/toolchain/src/module_candidates/fixture_packets.rs:566–602` (published
fixture route); ordinary adapter at 216–322 is a read-only exact-selection contract;
`bridge/haskell/test-source-boot/RequestInputsTest.hs:2594–2612` and relevant
carried-Bash fixture construction; test registration in Main.hs:68.
Read-only: `bridge/haskell/lib/Tidepool/QQ/Bash.hs:15–21`,
TypedSegment/Source demand/rename authentication, canonical source authority,
and existing production Original-product publication/support selection in Rust
(`tidepool/toolchain/src/declaration_join/planned.rs:23–42`,
`declaration_context.rs:783–867`, `artifact_inventory/compiler_projection.rs:5797–5824`).

## Replacement recipe and two-sided flow

BashQuote remains the sole owner of the audited literal expansion recipe:
Tidepool.QQ.Bash.bash -> Tidepool.Command.Types.bashCommand + Tidepool.Data.Text.pack.
Derive required owners from that recipe; no independently maintained second list.

Proposed API (opaque authority; named fields preserve the real recipe and retained
proofs, per [Astra round 6](../../reviews/astra/round-6-type-contract-review.md)):
`bqaQuoterName`, `bqaCommandName`, `bqaTextPackName :: !Name`, plus
`bqaRetainedInterfaces :: ![(ModIface, Maybe CanonicalInterfaceAdmission)]`.
Do not substitute quoteExp/lift/liftString names or replace admission proofs and
selected interface allocations with fingerprints. A `ModuleOwnerKey` map at the
admission boundary is useful, but does not replace retained authority evidence.

```haskell
bashQuoteRequiredOwners :: Set ModuleName
resolveBashQuoteAuthority :: HscEnv
  -> Map ModuleOwnerKey CanonicalInterfaceAdmission
  -> CapturedInterfaceInputs -> IO BashQuoteAuthority
```

The first function is demand metadata, not authority. The existing resolver's
source bytes, owner, export, Name and interface checks remain.

Producer: incorporate admitted HOME reexport owners from mi_exports into the
module dependency facts used by OptimizeCoreReachable. Core references alone
cannot see reexports or TH Name strings. Add audited expansion dependencies when
the observed quoter is authenticated as the shipped recipe. This must retain the
needed STG/recovery products without retainedCommand or fixture-only imports.
Do not make every observed module name an executable root. Preserve the
availability/selection distinction and exclude external World body recovery.

Consumer (`readWorldImportBasis`): quote-bearing parsed demand requests the
recipe's selected owners through `worldOriginalReferenceFor facts dep`, refusing
missing native selection even when a source file exists. Admission is per input:
a genuinely fresh quoter may combine fresh Command source with selected Text;
the presence of any selected recipe input does not require all three to be
carried. Selected implicit inputs remain in the basis and physical sources are
qualified against their original proofs. Only unselected inputs of a fresh
quoter can use fresh source downsweep.
Keep authored lexical import roots separate from implicit expansion input roots.
Preserve exact Name checks after refinement, shadowing/splice refusals and
`tcg_dus` accounting; never execute TH bytecode.

**Required handoff proof (still open, not established by the authored path alone):**
1. **Producer (`OptimizeCoreReachable`, `GhcPipeline.hs:7238–7290`)**: Include
   admitted HOME re-export owners from `mi_exports` in `moduleFactReferences`, and
   when `Tidepool.QQ.Bash` has admitted recipe provenance, add
   `bashQuoteRequiredOwners` (`Tidepool.Command.Types`, `Tidepool.Data.Text`) to
   `referencesByMod` so `rootA` emits their `Original` recovery products without
   `retainedCommand`.
2. **Rust Scope Selection**: `authored_support_context` (`planned.rs:29–40`)
   closes source imports, but World stage projection uses
   `source.compiler_dependencies().owners` (`compiler_projection.rs:5811–5824`)
   and `world_stage_roles` (6930–6942) assigns fragment roles;
   `CompilerInputProjection::choose_role` preserves already-selected receiving
   Original evidence (7049–7053). Verify the exact producer -> publication ->
   World selection -> next consumer
   route; product availability alone does not prove selected WorldOriginal input.
   If this route lacks the required native selection, fix its production owner
   with authenticated recipe demand, not a broader fixture selection rule.

   Preserve ordinary `admit_fixture_scope`'s exact requested `native_owners`
   contract (comment 216–217, equality assertions 272–322). It intentionally
   separates lexical reachability from native selection and supports refusal
   controls. Do NOT close its native roots transitively. For the positive case,
   use `FixtureIntent::Published` (566–602), which enters
   `prepare_frozen_production_entry` and `published_source_original_selection`.
   Supply a genuine direct facade import; inspect the existing
   `writeGenuinePublishedScopeWithContext` use at RequestInputsTest.hs:2215.
   Remove `bashOwners` and dummy imports only when this real route supplies the
   required authority. Ordinary exact packets retain the missing-selection negatives.
3. **Consumer (`GhcPipeline.hs:1442–1474`)**: Require `worldOriginalReferenceFor
   facts dep == Just ref` for each selected implicit input, and for the required
   implicit inputs of a carried quoter;
   missing selected authority (`InterfaceOnly`) refuses without inferring authority
   from names, HPT, or transitive TYPE presence.

## Unified import-basis handoff (`ARGON-W1-13`)

[Argon's repair cross-check](../../reviews/argon/wave-1-repair-crosscheck.md)
specifies the accepted single-map replacement in section 2.1. Qualification
precedes fresh-source downsweep; the basis retains admitted candidates until
actual import demand is known. Replace the positional pending record with
`WorldImportStageInputs` and seal one `WorldImportBasis` candidate map. Distinct
backing represents declaration facades, canonical source-less Originals and
validated physical sources. Pending physical backing cannot inhabit the sealed
basis. Derive temporary validation inputs from the stage owner; do not retain
parallel maps deciding a module's provenance. Coordinate fields migrate with
Task 1.1's nominal types without depending on an unavailable leaf module here.

Candidate availability and seed eligibility are separate from reached lexical
visibility. Source-less candidates come from admitted lexical/recipe roots or
canonical children of physical candidates. The latter are reachable only from
a demanded parent. Declaration facades stop traversal of implementation TYPE
requirements. Independently validated physical sources remain demandable by
actual imports, even when not reached from a recipe root. Preserve direct
authored source-less refusal and exact owner/qualifier/boot distinctions.

One `projectWorldImportBasis` serves early header roots (`Nothing`) and actual
graphs (`Just graph`) for `worldQualifiedSourceGraph`, `restoreWorldImportBasis`
and `WorldImportContext`. A physical parent with a source-less child must pass
the same walk at both boundaries. Reached physical sources emit source evidence
and lexical edges; reached source-less candidates emit virtual lexical edges
only. TYPE installation alone never grants visibility. Preserve source evidence
revalidation and always run `installLexicalInterfaces` for a nonempty TYPE basis,
even if the reached lexical graph is empty.

Delete `PendingWorldImportBasis`, `worldImportBaseLexical`,
`worldImportQualifiedSources`, `WorldQualifiedSourceAdmission`, `lexicalClosure`
and standalone `projectWorldQualifiedSources`. Keep `WorldQualifiedSourceImports`
only as derived reached-source output. Show the first interface diff and compile
the affected production/test target before migrating the full test matrix.

W1-20 requires cold/warm completed-receipt assertions for physical mixed input,
source-less recipe input and physical-parent/source-less-child closure, with
native/TYPE/implementation visibility/drift refusals. Use actual issued fixture
premises and `worldCellSourceSelection`, `worldCellExactImports`,
`worldCellTypeInterfaces` and exact Original references; Finder paths or counters
alone are insufficient.

## Phase-owned interface lifetime (`ARGON-W1-19`)

The blanket HMI replacement in the review is **not accepted**. See the
[coordinator's counterexample and questions](../../reviews/astra/wave-1-repair-response.md#iterated-owner-review-disposition-of-w1-13-w1-19-and-w1-20).
Pinned GHC's unfolding printer can omit templates, so the diagnostic's successful
127-character render does not establish which `lines` body failed. Existing
SOURCE tests require Make to retie current details while an old retained HMI
keeps its previous representation. Equal interface hashes cannot authorize
replacing those current knots. Also refuse present module/source-kind/hash
mismatches before any replacement; `_ -> home` must not erase conflict evidence.

The revised contract uses the existing reverse closure from planned boot nodes
in `sourceLoadDependencyGraph`. SOURCE-dependent owners keep Make's retied
details; ordinary owners use retained finalized/memo details. Accepted
candidates keep their existing installer. One helper replaces `restoreMemoHome`
and the separate World finalized-home restoration loop, and is called before
per-module preparation and after load.

Distinguish actual Make frontend, later checked frontend, and post-load barrier
with a named phase. Before comparing ordinary fingerprints, preserve a
same-owner Make boot HMI only during the actual Make frontend, backed by an
observed/planned boot sibling in the SOURCE-dependent region and a nonzero
interface hash (`/= fingerprint0`); an unfinished boot placeholder is not a
completed Make interface. Boot and ordinary
interfaces intentionally differ. A remaining boot entry after load or during
checked compilation, or an ordinary owner/source-kind/hash mismatch, refuses.
Frontend restoration may replace only present entries; post-load restoration
may install a missing ordinary home. Keep current linkables. Do not infer the
phase from the shared `beforeModule` function, which has two distinct callers.

Apply the same helper before and after `cpAfterLoad`: plan consumers need the
missing memo homes, while prefix/operand hydration can subsequently reinstall
older same-fingerprint support details. Keep one mechanism for both handoffs.
Use one completed-module snapshot per invocation, shared with the per-module
selected-product query. Retain the existing World-only unique-summary condition;
do not infer a broader source-summary rule for exact non-World providers.
The per-module plan hook performs the same closure installation: seal its
returned frontend environment after `cpBeforeModule` using the same snapshot
and phase, so the actual typecheck/simplify consumer sees authoritative details.

Review the first helper diff before tests. Run the three existing SOURCE-retie
controls alongside the ordinary mixed positive. Existing one-boot cases may
not exercise retained-ordinary/current-boot overlap; use a genuine two-boot
warm-target history to discriminate that phase if needed. An all-memo warm SCC
can skip `T_Hsc`, so source plausibility alone is not coverage evidence.

**Producer admission order and provenance (`A5-02`, [Astra round 5](../../reviews/astra/round-5-handover.md)):**
1. Do not call consumer `resolveBashQuoteAuthority` (`BashQuote.hs:72–119`, which
   queries hydrated interfaces) before pruning. Introduce this total accessor
   over the actual `ModuleObservation` sum (`GhcPipeline.hs:5090–5094`):

   ```haskell
   observationInterface :: ModuleObservation -> ModIface
   observationInterface (LoadedObservation loaded) =
     hm_iface (finalizedHomeModInfo (loadedFinalized loaded))
   observationInterface (CachedObservation _ entry) =
     hm_iface (finalizedHomeModInfo (payloadFinalized (gmePayload entry)))
   observationInterface (CanonicalObservation _ input) =
     hm_iface (canonicalOriginalHome input)
   observationInterface (HydratedObservation _ home _) = hm_iface home
   ```

   `loadedFinalized` and `payloadFinalized` already exist. The accessor is new;
   `PipelineModuleObservation` and `StagedOriginalObservation` are not base types.
2. Pass immutable interface observations with provenance to the proposed pure
   `bashQuoteProducerDependencies`. Fresh `LoadedObservation` and revalidated
   `CachedObservation` carry their actual home-observation evidence; borrowed
   canonical/hydrated observations carry their admitted interface association.
   A caller-supplied provenance tag alone must not grant authority.
   Authenticate exactly the recipe already owned by `BashQuote.hs:76–78`:
   `main:Tidepool.QQ.Bash.bash`, `main:Tidepool.Command.Types.bashCommand`, and
   `main:Tidepool.Data.Text.pack`, using shipped source fingerprints, exact
   module/unit and unique defining exports. Borrowed observations additionally
   agree with their selected canonical evidence and captured interface hash;
   fresh home observations need no preexisting `selectedCanonicalInterfaces`
   entry. Reuse the recipe/source constants, not a second list.
   This issues dependency metadata only. Consumer `resolveBashQuoteAuthority`
   retains its full hydrated Name, source and selected-interface checks before
   `bashQuoteExpression` lowers. `Tidepool.Bash`, `Exomonad.Shell`,
   `runLiteralBash`, and `bashQuoteLoweringAuthority` are not this source's APIs.
3. Preserve provenance-specific canonical observation (`ARGON-R4-05` retracted): `canonicalViews` installs
   `canonicalOriginalHome` at `6322` and `selectedLoadHomes` retains it at `6347–6354`.
   Do not add a second HPT install in `observeCanonical` or acquire canonical bodies merely to scan Core.
4. In Rust (`compiler_projection.rs:5811–5824, 6933–6942, 7049–7053`), Stage 1's
   `source.compiler_dependencies().owners()` (`consumed_source_home_imports`)
   includes all non-boot modules compiled in Stage 1 (`CanonicalPartialFacade`,
   `Tidepool.QQ.Bash`, `Tidepool.Command.Types`, `Tidepool.Data.Text`), and in
   Stage 2 `CompilerInputProjection::choose_role` (`7049–7053`) preserves
   `CompilerRoleIssuer::Receiving` (`ReusableOriginal`) when merging Stage 2's
   `InterfaceOnly` fragment into `ProgramSourceSupport`. Keep ordinary
   `admit_fixture_scope` (`fixture_packets.rs:216–322`) unchanged for negative
   controls and use `FixtureIntent::Published` (`566–602`) for the positive fixture.

## Deletions and traps

Remove retainedCommand, artificial facade Command/Text imports and manually
added native roots whose sole purpose was the Bash fixture workaround.
Do not remove genuine authored imports or legitimate general native-root setup.
Remove any duplicate recipe list introduced by paused WIP.

```sh
rg -n 'retainedCommand|bashOwners' bridge/haskell/test-source-boot
rg -n 'Tidepool.Command.Types|Tidepool.Data.Text' bridge/haskell/test-source-boot/RequestInputsTest.hs
```

First search should have no workaround matches; second requires manual purpose
review, not blanket deletion. A facade importing Command/Text to make the test
pass is specifically unacceptable. Producer pruning and consumer hydration must
each be tested with the other's workaround absent.

## Executable gate

```sh
swarm-build just test-native //bridge/haskell:source_boot_product_reuse_test --pattern 'World carried literal Bash keeps its original quoter without source'
swarm-build just test-native //bridge/haskell:source_boot_product_reuse_test --pattern 'exact bash metadata'
swarm-build just test-native //bridge/haskell:source_boot_product_reuse_test --pattern 'World Bash selected inputs survive mixed disk sources'
swarm-build just test-native //bridge/haskell:source_boot_product_reuse_test --pattern 'G3 compiler history'
```

Cover direct and reexported quoter, fresh and source-less cold/warm worlds,
missing Command/Text TYPE proof, missing native selection, local/source shadowing,
foreign quoter and non-expression splice rejection. Literal shell variables and
backticks must remain literal. Final Core/witnesses must name actual expansion
dependencies. No manual native-root rescue in a positive fixture.

Reviewer inspects actual producer products and the next consumer's authenticated
selection, not only a successful parse or presence of module names.

