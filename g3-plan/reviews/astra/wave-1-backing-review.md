# Wave-1 backing review: accepted direction and concrete contract corrections

Response to [Argon's backing resolution](../argon/wave-1-backing-resolution.md).
Source checked: dispatch base `331c7ad237`; compiler preparatory candidate
`c40c72f567826700ca7292b0493ebc07d3db3db4`. This is a design review, not a new
implementation dispatch. The corrections below are now folded into Tasks 1.1,
1.2 and 3.4. A subsequent constructor checkpoint must implement these contracts;
the uncorrected pseudocode is not a worker interface specification.

I agree with the concrete neutral backing direction. Moving the small admitted
records below their consumers can retain the actual encodings, canonical proofs
and certified rows without importing upper workflows or introducing a generic
callback layer. No new inventory identity is justified by the current trace.
The consumer trace explains why a backing parameter alone was insufficient.

Four details need to be explicit before a worker uses the proposed record sketch:

1. **Sealed rows must preserve their classified owner.** The proposed
   `AdmittedHomeGroup.admittedGroupInputs :: [NativeInputRow (Maybe Generation)]`
   is not the accepted final row type. `Maybe Generation` is appropriate to the
   new *pre-classification* projected-group adapter, whose actual input is a
   `GlobalDecl`. A sealed row needs `RecordedNativeInputOwner`: exact historical
   HOME coordinate, external World Original reference, retained generation, or
   unresolved/certified package evidence. Otherwise the next consumer must infer
   those owners again, and borrowed package seals/destination coordinates are
   lost. Retain ordered `RecordedNativeInput` rows in the admitted graph;
   keep any origin-specific raw rows as backing for validation, not a second
   executable-demand classifier. Evaluatedness and demand role remain separate.

2. **The reconciliation wrapper is not currently below the new leaf.**
   `ReconciledOriginalProducts` and its pure constructor/check live in
   `OriginalProductRoots.hs:32–54`, which is to consume the new inventory.
   `inventoryReconciledExact :: ReconciledOriginalProducts` therefore needs an
   explicit downward move of that thin validated record and reconciliation
   operation, or an inventory-owned replacement with the same refusal laws.
   Do not import OriginalProductRoots from StageNativeInventory. In contrast,
   `ModuleProductEncoding` is in the execution-schema library's ExecutionEncode,
   and `FinalizedModuleArtifacts` is already a lower module. Moving the
   certification witness records down is consistent with their neutral fields.

3. **Relocated maps must not preserve the old fallback classifier.** A
   `CertifiedStageNativeStore` is useful, but renaming `targetOriginalReferences`
   to `certifiedStoreOriginalReferences` alongside binder-owner maps does not
   by itself close the deletion gate. Specify one exhaustive owner query over
   the sealed partition. Any retained lookup indexes are derived from it; callers
   must not try HOME, then Original, then prior in their own order. Exact
   historical group edges remain separate from current namespace lookup, and
   base-World Originals must remain absent from staged-HOME binder availability.
   Certification still independently validates its emitted witness/use closure;
   moving admission conflict checks does not delete that independent gate.

4. **The constructor fence must include the paths it claims to forbid.** The
   revised G3-C02 table names `Internal.hs`, but its `src/Tidepool/*.hs` importer
   glob omits nested source modules and test/support modules. If the contract
   forbids tests from importing Internal, the declared input roster and rule
   need those importers too. Keep the checker bounded and test its actual
   declared snapshot against the intended path set, as in the first checker
   checkpoint. Do not claim a whole-library fence from a top-level-only scan.

The exact next interface review should show an emitted and a borrowed group
entering the one sealed owner query, then a target and a later-prior consumer
using those retained facts. It should also identify the old records/maps/scans
deleted by that slice. These refinements do not require another owner, registry,
inventory identity, or replay mechanism.
