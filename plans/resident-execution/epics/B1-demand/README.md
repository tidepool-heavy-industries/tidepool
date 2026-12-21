# B1 · Issue HOME demand before projection

Start in `bridge/haskell/src/Tidepool`. The demand owner takes
`CompilerProducts.newOriginalProductWorklist`, `StageNativeInventory` root
resolution and the selected-group call in `ExecutionProjection`. Coordinate
the request and GHC observer changes with the integrator. Agree on the
source and binder keys with [B2](../B2-preparation/) before sharing results.

## First check

```sh
swarm-build --disk-growth-gib 3 -- just --set native_profile production test-native //bridge/haskell:prepared_stg_pipeline_test --pattern '/original product catalogue/'
swarm-build --disk-growth-gib 3 -- just --set native_profile production test-native //bridge/haskell:planned_declaration_test --pattern '/certified original declaration lifecycle/'
```

The catalogue now predicts groups before original projection. It uses
the complete prepared roster and forces references only for reached groups.
It compares selected lowering against the eager closure from `consumeSafe`
through `safeValue` to the private recursive pair. It also demands an
unrelated sibling and makes the existing helper an auxiliary. Both acquire
answer-type evidence. Preserve this role in projection reuse keys and
compare complete groups under matching roles.

This check uses executable lowering on fresh prepared modules. Extend it
to the actual Original HOME scope, retained owners and publication roots
before switching production issuance.
Drop one transitive edge and add an unrelated group in separate controls.
Verify both differences are detected. The declaration case exercises implicit
instance, default method and pattern synonym implementations.

## Break the cycle

Today the GHC completion observer projects originals before the completed
request has its roots. The native branch of `prepareArtifactsWithProjectionIntent`
then certifies the inventory to learn which groups belong to the target.

1. First compute demand alongside the existing producer and compare against
   final witnesses in tests. Resolve entry, additional entries and present
   auxiliaries against compiler-issued outlines. A missing required root
   refuses. Preserve the whole recursive group of each local definition.
   Distinguish prospective imports from admitted executable bindings.
2. Carry the actual `issueDeclarationPublicationRoots` result issued from the
   completed interface into discovery and reuse it in
   `stagedDeclarationInputReferences`. The checking scaffold supplies no
   authored exports. A purely structural declaration still publishes its
   interface and source even with zero native groups.
3. Change `projectOriginalHomeModuleInputs` to pass selected ordinals into
   `projectPreparedModuleGroupResultsWithIdentities`. Preserve HOME ownership
   checks and the original ordinal. Package projection uses a neutral code
   ordinal that would collapse distinct HOME groups. Feed new HOME
   edges back into the same worklist until closed. Preserve exact historical
   edges, retained generations, package occurrence order and World callbacks.
   Keep target-specific roots and ordered uses separate from stage-wide work.
   Reconcile with `packageProjectionDemandSeeds` and
   `requiredAdmittedOriginalPackageDemand` after projection. Counting only
   prepared globals misses local definitions and publication obligations.
4. Hand [B3](../B3-fragments/) each target's selected groups, publication
   roots and exact edges. Require an independent closure check before any
   publication. Keep portable compilation outside native admission.

## Exit

For fixed roots, adding unrelated valid and unsupported siblings must preserve
the selected logical binders and dependency shape. An edited source can
change owner identity and ordinals. Require exact identities on repeated
demands against the same source and projection inputs. Selecting the unsupported sibling must refuse
before publication. Show local, external, publication and retained counts
separately, including shared roots and an empty set. Investigate any difference
from issued edges before enabling pruning. A full inventory computed solely
to discover demand leaves this epic incomplete.
