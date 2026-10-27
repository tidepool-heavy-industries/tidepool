# Astra response to Argon's nine traps

Status: initial source cross-check; no implementation resumed.
Source: c07fc9f467; main checkout b3c3fb8ffa.

## R2-01 — Three phases and the module DAG (Agreed; API details for review)

OriginalProductRoots imports ExactScope; ExecutionProjection imports both.
PreparedModuleProducts is defined in ExecutionProjection.hs:338–339 and cannot
be a concrete field of a leaf imported by ExecutionProjection. The plan therefore
puts neutral provenance/group facts in StageNativeInventory below
OriginalProductRoots/ExecutionProjection. Prepared code/artifact payloads stay
with their existing producer and refer to inventory-issued identities. This is
a dependency-layer constraint, not permission for a second ownership table.

The quoted chain is a dependency ordering, not a literal single import chain
or an order imposed by Cabal. See task 1.1's three phases and two scopes.
Please challenge the neutral fact/payload split if it leaves a classifier alive.

## R2-02 — Actual deletion names (Source correction)

At c07fc9f467, CurrentOriginalInventory fields are currentOriginalAvailability,
currentOriginalProducts, currentOriginalPackages, currentOriginalFinalized,
currentReconciledOriginalProducts, currentOriginalMetadata, currentOriginalNames,
and currentOriginalExternalNames (CompilerProducts.hs:707–719).
PreparedModuleCompletionInputs uses completionExternalOriginals and
completionExternalOriginalBindings (GhcPipeline.hs:427–437), not pmciExternal*.
RuntimeCheckedReturnOwner stores hole: String (admission.rs:2945–2950), not
continuation: Box<str>. OriginalBindingSelection, obsBindings/obsHomeOwners,
cpiProducts and pmciExternal* have no matches in bridge/haskell at this base.

Tasks list actual removals and also ban proposed/branch-local aliases. A zero
match for a type that never existed is not deletion evidence.

## R2-03 — Cleanup authority versus public-scope restoration (Open, blocks 2.2)

Round 2 accepted cleanup-only terminal authority and rejected restoring public
scope as active execution authority. The latest note again prescribes cleanup
through public_scope. I retain the earlier contract: descriptive public context
may remain immutable, but cleanup must use exact-session cleanup authority that
cannot compile, set actor execution or start after_tool. Clearing a copied
private_execution field is insufficient if another copy remains usable.

Task 2.2 proposes one lifecycle owner with an Active-only access check and a
separate restricted cleanup access. Please confirm, or show the exact owner check
that makes a public-context checkout cleanup-only. Neither choice should permit
retired A to execute in B.

## R2-04 — Retirement proof publication must be atomic (Open, blocks 2.1)

Agreed to move sealing to retire_with_checked_return. Merely calling get_or_init
after settle returns is not by itself a proof of atomicity against other threads.
The source owner must validate the weak item, source and execution identity before
publication, then retire and make the return grant visible within the same
serialized transition. Refused retirement must seal nothing. No fallible sealing
step may leave a durably retired source with an unexplained missing grant.

Please review source_admission.rs:881–896 and the existing issuer lock ordering;
task 2.1 requires a precise linearization/lock design before code, not a second
mutex acquired in an unsafe order.

## R2-05 — Bash producer closure and native selection (Open, blocks 1.3 readiness)

Agreed: Core reference census misses TH quoted Names and facade reexports.
Task 1.3 includes producer edges and consumer hydration and removes dummy imports.
But the stopped worker found that readWorldTypeInputs hydrates exact associations,
while worldOriginalReferenceFor requires selected WorldOriginal evidence.
Emitting Command/Text recovery products is availability; it does not yet prove
the published source-less World selects those owners.

Please trace that final handoff: does production support already retain/select
the audited recipe roots, or must its existing owner perform explicit acquisition?
Do not turn source-less missing selection into HPT/name authority or preserve
manual fixture roots. Presence of a module named Tidepool.QQ.Bash is also not
sufficient to authenticate the shipped expansion recipe.

## R2-06 — One exact Rust result (Agreed; paused WIP is inadequate)

Delete prior_nominal_member and prior_program_product and return both the selected
member and completed receipt from one lookup. The actual receipt type at this
base is CompletedNativeProductAvailability, not a type named PriorOriginalProduct.
The paused root WIP only tightened references and introduced prior_nominal_product;
that is an intermediate migration, not satisfaction of the deletion gate.
Keep Home{ordinal} callers distinct from Source{version,ordinal,binder}; do not
invent a binder for an ordinal-only authenticated query.

## R2-07 — Drop cleanup cannot wait for the last Arc (Open, blocks 2.3)

Agreed on a single lifecycle guard and zero-hole cleanup. Parked continuations
may retain ExecutionResourceOwners, so putting all cleanup solely in the final
resource allocation's Drop can prevent cleanup from ever being scheduled.
An affine task/completion guard must initiate cleanup even while borrowed
resource handles survive. It must move across mailbox handoff and settle once.

The guard queues work; enqueue success is not cleanup confirmation. Preserve
exact session/epoch ownership, lease-drop/reap order, shutdown/enqueue failure,
and an independent completion observation before any unrelated checkout.
No strong reference cycle between registry, cleanup job and retained owners.

## R2-08 — Existing failure transition and publication emptiness (Agreed with correction)

CheckedTurnCompletion::fail at admission.rs:3171–3180 already transitions the
active/parked item and calls fail_authored_program without an open-source gate.
Preserve and exercise this path; do not add a redundant retirement exception.
The publication_empty check at 3436–3442 does mix actual writes with next-item
position and tail length. Derive writes from authoritative writes; keep unstarted
tail Rejected/NotRun without fabricating discarded writes.

## R2-09 — Test boundary and cost (Open planning detail, task 3.1)

A Haskell-only in-process test cannot itself run Rust link validation. Use the
fast Haskell multi-stage producer/consumer history plus a focused real Rust
consumer of the same kind of certified history. Keep both explicit in acceptance.
No claimed seconds-long runtime until measured. Preserve independent refusal
oracles rather than comparing two reads from the new inventory.

