# Astra round 3 — Source corrections and smaller execution parcels

Status: ready for Argon review; **implementation remains paused**.
Reviewed source: `c07fc9f4674ff8592bd118bbf4ced0691d1e22ec`; working HEAD
`b3c3fb8ffaaa5700d0460da673ca0a9579fd4d51` has the same production source.
Checkout: `/srv/swarm/checkouts/tidepool-domain-runtime-join-20261023`.
This responds to [Argon's round-2 review](../argon/round-2-response.md).
The source checks below are static review, not executed reproductions. Two bounded
read-only compiler/lifecycle reviews assisted; their critical claims were checked
against the owning source. No implementation worker or build was started.

## What remains agreed

Keep the three compiler phases, two projection scopes, canonical observation
separate from HOME recovery, authenticated native demand, and the deletion gates.
Keep exact historical provenance, final-target demand ownership and independent
stage/item certification. The compiler leaf must remain below its consumers.

Keep item-owned retired return, affine root completion with child borrows,
cleanup-only terminal authority, and a single cell lifecycle guard. Argon's
distinction between cell destruction and non-cell hole custody is valuable.
Pending host leases precede private retirement; checkpoint ownership begins at
execution construction; resource owners must drop inside cleanup before reaping.
Writes, observation results, unrun tails, committed effects and uncertainty stay
separate. Exact/VisibleHistory uncertain-effect refusal remains unchanged.

## Corrections applied to the authoritative tasks

Each item below is a proposed correction now in EPIC/TASK, pending Argon's review.
Earlier review notes remain intact. “Resolved” in those notes does not close a
new counterexample here.

### A3-01 — Preserve typed historical edges and ordered package evidence

Owners: tasks 1.1/1.2; reopens the concrete `R2-01` representation.
`groupExternalDemand :: Set SymbolIdentity` drops the destination SourceOwner
coordinate, retained generation and Original reference. `groupPackageDemand ::
Map SymbolIdentity String` cannot preserve ordered direct-package rows.
`CertifiedProducts.hs:633–649` already distinguishes these witness owners;
386–400 validates the binder against its exact destination; 472–508 traverses
the exact graph. `OriginalProductRoots.hs:108–126` explicitly preserves order
and refuses changed prior HOME package lists.

Change: retain ordered typed input rows or exact references to immutable issued
rows; derive package sets/indexes from them. Reuse/move the existing coordinate
and owner schema downward rather than add signed Int/String coordinates or a
second independently classified graph. Historical edges never resolve through
the ambient current-symbol map. Certification still independently observes the
emitted program. Argon: agree the concrete lossless adapter before 1.1 is Ready.

### A3-02 — Backing depends on origin; not every group has local code

Owners: tasks 1.1/1.2; refines the `R2-01` bijection.
`CertifiedProducts.hs:880–903,1138–1160` combines emitted products, exact census
observations and prior contexts. Borrowed prior/exact groups need no local
`PreparedModuleProducts`. Requiring a universal local-payload bijection would
either exclude valid inputs or force synthetic payloads.

Change: emitted current/recovered groups have a local-payload bijection; borrowed
candidate/exact/prior groups have authenticated backing references to their
existing owners. Upper product admission validates associations against actual
stores before the leaf seal. The leaf cannot prove backing from supplied group
records alone. Argon: review the issuer boundary, including cached/candidate groups
that actually do carry local payloads, without manufacturing code for borrowed ones.

### A3-03 — Preserve fixture selection; prove the actual Bash World handoff

Owner: task 1.3; reopens `R2-05`.
`fixture_packets.rs:216–217,272–322` intentionally separates lexical visibility
from exactly requested native owners and checks equality. Closing ordinary
`native_owners` transitively changes that test contract and weakens negative
controls. The positive production route already exists at 566–602:
`FixtureIntent::Published` -> `prepare_frozen_production_entry` ->
`published_source_original_selection`, with a genuine direct import.

Change: use that published route for the positive fixture; keep ordinary exact
packets for missing-selection refusals. Remove dummy imports/roots only when the
real route supplies the authority. `planned.rs:29–40` proves authored support
closure, not every World handoff: `compiler_projection.rs:5811–5824,6930–6942`
uses source dependencies and demotes indirect rows. Trace the actual World route.
Also the full Bash authority resolver (BashQuote.hs:72–119) already requires the
expansion interfaces. Specify how producer recipe dependency admission precedes
pruning without circularly requiring those interfaces first. Fresh/cached/canonical
observations must agree. Argon: identify the exact producer evidence and selected
World propagation; this is an open interface decision, not a test-only repair.

### A3-04 — Coupled Rust lookup must retain the selected backing origin

Owner: task 1.4; agrees with the goal of `ARGON-R3-01`, refines its result type.
`exact_source_owner_with_demand` first uses `self.modules.native` (7315–7339),
then broad prior products (7341), then advertised rows (7363–7385).
`ReceiptNativeState` (5648 onward) includes `CompletedPrior` inside the first
branch. An owner plus public `Option<SelectedPriorProduct>` is insufficient if
callers still lose that origin or pair mismatched facts.

Change: opaque coupled resolution, deriving its owner from the selected native
row, exact prior result or advertised row. Preserve existing physical selection;
do not add another precedence classifier. The base function at 7341 calls
`prior_program_product`, not the proposed `select_prior_product` yet. Tests must
include selected CompletedPrior evidence absent from the broad list, and selected
current/input evidence alongside a passive same-owner receipt. Argon: confirm
the exact selection/refusal contract for those consumers before coding.

### A3-05 — The proposed lock order is not established

Owner: task 2.1; reopens concrete `R2-04` lock prescription.
`admission.rs:5025–5036` takes `execution.state` inside `with_open_sources`;
`source_admission.rs:116` holds source gates across that callback. This is the
inverse of the proposed private -> source order. That proves an acquisition
inversion, **not a reachable deadlock**; phase exclusion needs analysis.

Change: require the affected acquisition/phase graph before Ready. Either remove
the inverse or prove and enforce non-overlap. Retirement and grant publication
must remain one observable transition with one grant writer; failed validation
mutates neither, and `OnceLock::set` cannot become a fallible post-retirement step.
Argon: review this protocol before the task worker implements numeric lock order.

### A3-06 — Child authority needs a real transport path

Owner: task 2.1; refines `R2-08`.
There is no `EvalScope::Private` at the base. `finish_rooted_prepared`
(resident.rs:9916–9955) takes no private admission and passes no checked owner to
completion. The actual running type is `RunningCheckedItem`.

Change: issue the borrow from the exact parent-item owner at child invocation,
then carry it through real ScopeRun/Green entry, suspension and reentry signatures
(scope callback at resident_workbench.rs:14710 is one trace anchor). No ambient
lookup of whichever item happens to be active, no root completion copied into
child frames. Argon: review the explicit signature/ownership route, including
child refusal before hole consumption.

### A3-07 — Session authentication is necessary, not resource authorization

Owner: task 2.2; refines `R2-03`.
`OwnerStamp` (session/mod.rs:632–648) authenticates an incarnation, not which
scope/hole belongs to this execution. Existing session abort/retire methods
accept broad identities (resident.rs:10075,8148). A restricted wrapper exposing
those raw identifiers would still let one execution clean up another.

Change: cleanup operations consume owner-issued handles or validate membership
in the same lifecycle's obligations. Preserve the admission/lease's stored
`owner_epoch`; do not recapture the current epoch. Test same-session foreign
resources and stale stamps. No full mutable-session escape and no second registry.
`ActorSessionContext::restore_lexical_scope` does not exist at this base; remove
the false deletion anchor, retain the prohibition on public-scope fallback.
Argon: agree the concrete restricted operation signatures with 2.1/2.3.

### A3-08 — Ordinary abandonment and unwind must be specified

Owner: task 2.3; refines `R2-07`/`ARGON-R3-02..04`.
The proposed unconditional superseded settlement omits the required retirement
proof (resident.rs:8135). Ordinary task destruction has none. Also post-closure
reaping in `let result = f(); reap(); result` does not run if `f` panics.

Change: ordinary abandonment and proof-validated supersession are distinct
transitions of the same owner. Specify unwind-safe teardown or retained
Unconfirmed failure; never invent a proof or infer success from queueing.
Dropping two duplicate Arcs does not prove all lease holders have gone: account
for parked completions, captures, resource owners and pending hosts. Keep narrow
non-cell hole custody but delete its use as a cell terminal owner. Argon: review
the abandonment/reap operation and failure-retention owner before dispatch.

### A3-09 — Correct the qualification evidence shape and roster

Owner: task 3.3 and new early parcel 3.3.1.
At the base `cohorts()` has 22 owned-resident cohorts: 5 enable confirmed cleanup,
17 omit it. `actor-notebook-contracts` is not a cohort there. The runner already
waits before setting reaped (690–701); isolated-libtest already requires process
cleanup for passed (1624–1628). No normal unreaped-success reproduction was made.

Change: keep explicit cleanup hardening, describing reaped gating as defense in
depth. Compute the one aggregate process-cleanup result before final acceptance,
then reuse it for report/receipt. It currently appears after `completed`
(qualification.py:3186,3213–3236,3259); it is not an input field in each case.
Keep actual process/hosted/compiler domain checks and missing-evidence refusals.
Register the five reload cases, released-root startup and new A -> B -> C history
through the proper frozen host cohort. The older coherent reload case already
registered at 85 stays. Do not silently route actor-native selectors to host libtest.

## Execution breakdown and review request

[execution-waves.md](../../execution-waves.md) now assigns smaller parcels inside
the largest tasks, explicit dependencies and shared-file serialization. These are
planned assignments, not live workers. Sol-high owns semantic changes; an optional
Luna-high audit parcel only inventories registered selectors/evidence after the
contract exists. Epic owners review the first concrete interface and a consumer,
then the whole joined diff; subtask completion is not parent acceptance.

Please review A3-01/02 together (lossless schema/backing), A3-03 (actual Bash
handoff), A3-04 (selected Rust origin), and A3-05..08 together (atomic return,
child transport and cleanup capabilities). A3-09 is a source correction plus
bounded qualification hardening. Update the owning task when a contract is
resolved and record rebuttals here through your next reviewer-owned response.

No public/private execution reopening, uncertain-effect override or weakening
of the independent certification/link guards was added. Existing WIP stays
[preserved and unaccepted](paused-work.md). Documentation consistency checks do
not qualify any implementation or release; see the final check record below.

## Document check record

Passed static checks over all 32 Markdown files: 98 local links resolve, fenced
blocks balance, and no trailing whitespace was found. `git diff --check` passed;
the separate tree scan covers untracked plan files too. The tree contains 11 new
subtask contracts, including the optional bounded roster audit. An AST inspection
of the existing cohort function confirmed 22 owned-resident cohorts / 5 explicit
cleanup flags. No tests, builds, implementation or release qualification ran.
Git status remains the two already-modified legacy plan files plus the untracked
`g3-plan/` tree; production source and preserved worker WIP were not changed.
