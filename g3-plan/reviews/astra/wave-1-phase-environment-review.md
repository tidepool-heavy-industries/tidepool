# Joint design review: compiler input and phase-environment ownership

Implementation is paused for this bounded Astra/Argon design review. Preserve
the candidate and evidence; do not add another restoration or qualification
fallback while deciding the owner boundary.

## Exact checkpoint

- Integration code/tooling remains `878cd0ff2434b13199506b4242689ff546d146df`;
  review/evidence checkpoint before this note is `4bd72a6456`.
- Bash production candidate: `e74d4769df665164cf4d27cea5948558e277047a`.
- Bash checkout is clean at `90d1e84d41b0f089c26bc1b09502a74ede4ea1d5`, adding
  test-only `5f3cca4863` as an uncompiled two-boot control. Nothing is integrated.
- Worker checkout: `/srv/swarm/checkouts/tidepool-g3-w1-bash-20261026`.
- Evidence: `/srv/swarm/evidence/inanna/g3-wave1-20261026/bash/` and the sibling
  `compiler-oracle/text-lines-knot-review/` directory.

The production candidate compiles. All three maintained SOURCE-retie controls
pass (one selected/executed case each). The mixed Bash leaf fails, **1/1**, in
214.16 seconds, after thirteen internal variants and sixteen declaration
attempts complete. The formerly failing fresh-quoter/Command + selected-Text
case passes cold and warm; its TYPE-only and source-drift refusals also pass.

The next case, `local-shadowed-quoter`, fails during canonical source
qualification with `ExecutionSourceResolutionChanged (main,Tidepool.Effects.Core)`
and `WorldCellUnavailable`. It never reaches the intended unsupported-quoter
authentication control. Three later variants do not execute. The failing
expected/actual canonical import association has not been isolated, so neither
a malformed fixture nor a product resolution defect is established yet.

Each case creates an independent source frame. The failed case retains generated
Effects sources but omits library sources; selected native recipe authority is
present. The preceding Text drift is confined to its own frame, and qualification
initializes its own Finder. No source-backed contamination explanation has been
found. A physical parent with source-less canonical children is a supported
composition to investigate, not grounds to weaken the test or reject it by fiat.

The bounded trace identifies a concrete lost distinction. The failing run emits
`world.cell.qualified_source_owners count=1` before the error: initial physical
qualification and graph projection succeeded. Failure occurs in the second
validation in `captureHeldWorldSourceSelection` (`GhcPipeline.hs:10501–10514`
at `e74d4769df`). That consumer calls `readWorldSourceInputs`, whose documented
result is canonical source/type **custody**, including every `SourceOriginal`
in the demanded TYPE closure (`ExactScope.hs:2734–2752`). It then constructs
`proofs = Map.map worldSourceEntryProof entries`.

The shared validator uses membership in `proofs` to decide which interfaces are
physical claims versus source-less exclusions/Finder locations
(`GhcPipeline.hs:10659,10733`). Initial qualification supplied only physical
candidates. The later consumer supplies all canonical Originals, so an admitted
source-less child can silently become a physical claim and lose its exact Finder
registration. The reclassification is confirmed in source; the specific failed
Effects.Core import tuple still needs isolation. A possible reduction of the
TYPE closure is a separate hypothesis, not the established cause.
The apparent `env` versus `installedEnvironment` variable difference is also
not proof of a lost Finder: `registerBackedInterface` mutates their shared
Finder cache. The read-only review found no defect in that variable distinction.

This makes the source-custody/physical-claim boundary an explicit part of the
joint design decision. Do not fix it by copying another disk-presence filter
into the later consumer. Physical claims must derive from the same admitted
source basis, with a controlled extension if actual graph demand discovers a
previously unadmitted owner. Preserve legitimate revalidation and later demand;
do not assume the initial basis already contains every future root.

## Why step back here

The candidate removes six competing import-basis routes and consolidates two
HMI restoration implementations. That is useful progress. However, source review
then required the same restoration on both sides of `cpBeforeModule` and
`cpAfterLoad`: those hooks can reinstall full prefix/operand TYPE closures,
including same-fingerprint older details, after the authoritative association
has been selected. A shared helper alone does not prevent a later writer from
undoing the decision.

This is the architectural question: **who issues the complete environment that
the next compiler phase may consume, and what prevents an intervening hook from
reclassifying or replacing its admitted owners?** More helper calls are not our
completion criterion. Nor does this symptom justify rewriting unrelated compiler
or runtime machinery without tracing the actual contracts.

## Reconstruct the whole flow before choosing the replacement

Trace one physical/source-less history through these actual owners:

1. Captured World sources, selected TYPE/native evidence, lexical roots and
   implicit recipe roots enter `readWorldImportBasis`.
2. `qualifyWorldImportSources` supplies `SourceValidationInputs` to canonical
   validation: fresh downsweep/source observation, selected-interface hydration,
   `SourceCompatibilityInputs` installation, resolution and usage revalidation.
3. `projectWorldImportBasis` derives early header and actual-graph visibility;
   hydration custody alone remains insufficient for a lexical grant.
4. Make receives its load graph and issues phase-specific environments, including
   temporary boot interfaces and current SOURCE reties.
5. App-owned per-module and post-load hooks restore prefix/import/operand inputs,
   resolve demand and aliases, and expose the resulting environment to checking,
   simplification, Original-product preparation and later certification.

For every transition record the input evidence, output environment, mutations,
consumers and refused states. Distinguish necessary source revalidation from
duplicate provenance decisions. Trace which operations continue using an earlier
environment after an installer returns a new one; do not assume a shared Finder
or a matching interface hash makes those environments interchangeable.

## Questions for Argon and Astra

1. **Replacement owner and deletion:** Can one phase-preparation owner construct
   the ready environment from admitted inputs and Make's current phase, replacing
   app-owned environment-mutating hook composition and corrective restoration?
   Identify exact records/functions/callers that disappear. A wrapper around the
   same uncontrolled writers is not an accepted replacement. Preserve GHC's actual
   SOURCE protocol rather than trying to replace GHC Make itself.
2. **Relationship to the approved inventory:** Which module-provenance facts
   already belong to `StageNativeInputBasis`, and which must exist earlier during
   GHC loading? Do not create a sixth standing map or move a post-finalization
   inventory earlier than its evidence exists. One owner can issue several
   phase-specific selections; a universal flat environment is not required.
3. **Qualification versus execution environment:** Where does canonical source
   validation obtain its authoritative physical/source-less selection, and how
   does later demanded source capture preserve or extend that selection? Isolate
   the Effects.Core expected/actual association; the shared Finder observation
   above rules out a variable-name-only diagnosis. Keep physical-source receipts,
   source-less canonical edges, implementation-only TYPE custody and authored
   lexical privilege distinct through the proposed interface.
4. **Small discriminating gate:** Before further implementation, agree on a
   history that composes physical parent/source-less child qualification,
   current ordinary details, Make-owned boot/retied details, and a downstream
   consumer. Preserve the negative source/native/TYPE/visibility controls. The
   two-boot guard-order mutant and old/current representation observations must
   expose the intended failure, not merely exercise the producer's helper.

Compare a complete owner replacement with a bounded completion of an existing
owner using the same histories and deletion obligations. Prefer the smallest
design that makes contradictory associations unrepresentable or refuses them
at their issuing boundary. Do not choose scope by the size of the latest error.

## Frozen work and resumption

The two-boot metadata producer finished successfully; its JSON and log are
retained. The generated resource roster is still stale for the five new fixtures.
The component generator, fixture compile, two-boot baseline/mutant, expanded
mixed receipt matrix and integration remain unrun. Exact pending command:

```sh
swarm-command python3 scripts/buck2-haskell-components.py --metadata /srv/swarm/evidence/inanna/g3-wave1-20261026/bash/argon-w1-19-two-boot-cabal-metadata.json
```

Resumption requires a shared owner/deletion decision and its first consumer
contract, recorded here or linked from this note. No production changes, new
fallbacks or broad qualification are authorized by a clean static review alone.

See the [live ledger](../../wave-1-checkpoint.md),
[Astra's source review](wave-1-repair-response.md), and
[Argon's cross-check](../argon/wave-1-repair-crosscheck.md).
