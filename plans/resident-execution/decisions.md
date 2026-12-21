# Decisions and experiments

## Keep the working compiler while moving demand earlier

GHC owns desugaring, simplification, dictionaries, interfaces and preparation.
Rust owns values and execution. Today the completion observer can project
before the request knows its full roots. Prove the new selection first
against the same accepted eager program. Switch issuance only with the
matching admission and recovery readers. A changed persisted format requires
a fresh matched bundle and explicit old-version refusal. Leave old evidence
and running bundles intact.

**Stop rule.** If identities vary with the requested subset, keep full
preparation for that component until B2 can separate canonical identity
from the filtered view. Do not let that fallback authorize unrelated
groups. If discovering all roots costs as much as producing the bodies,
measure the earliest point where the required facts are available and
move discovery there.

## Remove unused metadata at its source

The [integer comparison](evidence.md) shows why B comes first. Almost all
constructor repetition is outside the projection. Check the residual on
display, declarations and later consumers before introducing a shared
table. Count distinct complete rows, total rows, type nodes, emitted bytes,
allocation and live bytes separately. Shared layout does not imply shared
nominal identity, host IDs, capabilities, constructor replies or site evidence.

If type expansion still dominates, the following experiment can proceed
independently on the selected closure.

1. In `bridge/haskell/src/Tidepool/TypePolicy.hs`, trace
   `internDeclaration` through `binderKinds`. Measure closure from actual
   sites and replies. Separate kind-only dependencies from field and
   executable uses. Test a distinguished representation only for an exactly
   recognized lifted kind via GHC's `isLiftedTypeKind`. Keep general kinds
   and genuine runtime representation values.
2. Coordinate the graph version with `ExecutionEncode` and
   `tidepool/repr/src/type_graph.rs`. Preserve scoping, free variables,
   alias application, nominal identity, field strictness and effect checks.
   In particular, `type_graph/cursor.rs::contains_effect` checks forall
   kinds. Removing all kind edges loses observable behavior.
3. Run the cursor case
   `effect_summary_uses_result_syntax_and_forall_kind_but_not_metadata_or_fields`
   and `declaration_join::authored_tests::typeable_tuple_retains_canonical_package_global_certificate`.
   Add a higher-kinded parameter, explicit Typeable use and an otherwise
   identical ordinary parameter. Preserve the original independent GHC
   result, typed refusals and recovery. Measure the matched full turn.

## Avoid speculative retention

C1, C2 and C3 start with distinct counters. A transfer hit can leave a
validation walk and an immutable proof hit can leave a fresh binding
decision. If selective production removes either walk, close that work
with paired evidence. Introduce additional retention only for measured
repeated work and within the existing owner's lifetime and charge policy.

A 10× improvement over the previous 3.803 s hosted median means roughly
380 ms through the next request. A 100× improvement means 38 ms. Group
ratios do not predict either result. Re-rank the critical path after each
join, especially host work outside compiler service and worker queueing.
