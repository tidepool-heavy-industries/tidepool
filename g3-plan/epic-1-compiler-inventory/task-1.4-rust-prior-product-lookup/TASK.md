# Task 1.4 — One exact prior-product lookup and result

Status: deferred from the reliable interactive core unless a reachable core defect
requires a bounded repair. Preserve joined authority and evidence; no further
migration or full-matrix prerequisite is dispatched here. See the [current scope](../../README.md).

## Deferred design and retained checkpoint

Prior-scope checkpoint: exact Source lookup and recovery repairs joined at the
[live-ledger checkpoints](../../wave-1-checkpoint.md). Preserve crossed-coordinate,
current-selection refusal and exact historical selection through downstream joins.
Full compiler matrix and final deletion acceptance remain open. Replacement
contracts below govern preservation; they do not dispatch another resolver.
Parent: [Epic 1](../EPIC.md).
Own `tidepool/toolchain/src/certified_products.rs:503–537, 712–773, 5072–5112, 5249–5343,
5815–5978, 6414–6546, 7233–7385, 9045–9072, 9153–9168, 19347–19845` and
`declaration_context.rs:1299–1355, 9435–9448, 13761–13770`.
Read-only upstream: authenticated Source/Home references, completed receipt
issuance and selected native group permission. Source names/version alone are
not evidence of a matching binder or physical issuer.

## Replacement interface (`A3-04`, `ARGON-R4-01`, `ARGON-R6-02`)

Delete both `prior_nominal_member` and `prior_program_product`. Replace raw
5-argument `(unit, module, version, ordinal: Option<u32>, reference: Option<PriorNativeProductReference<'_>>)`
parameter lists and lossy Source-query construction
with self-contained query types (`ARGON-R6-02` in [Argon round 6](../../reviews/argon/round-6-type-hygiene-and-anti-jank.md)):

```rust
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PriorNativeProductReference<'a> {
    Home {
        unit: &'a str,
        module: &'a str,
        version: Option<&'a ModuleVersion>,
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceDemandPolicy {
    NominalMetadataOnly,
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

fn select_prior_product(
    &self,
    reference: PriorNativeProductReference<'_>,
) -> CertResult<Option<SelectedPriorProduct<'_>>>;

fn resolve_exact_source(
    &self,
    query: SourceReceiptQuery<'_>,
    demand: SourceDemandPolicy,
) -> CertResult<ResolvedSourceOwner<'_>>;

// Opaque outside the owning selection implementation. Proposed internal cases:
enum ResolvedSourceOwner<'a> {
    Selected(&'a ReceiptNativeSelection),
    Prior(SelectedPriorProduct<'a>),
    Advertised(&'a NativeTransportAvailability),
}
```

Provide `SourceReceiptQuery::from_import(import: &'a ReceiptImportOwner) -> CertResult<Self>`
(which binds `unit`, `module`, `module_version`, `original_ordinal`, and `binder`
without `..` field dropping) and `query.as_prior_reference() -> PriorNativeProductReference<'a>`.
Share a verified exact group/binder membership primitive where the actual
selected backing permits it; do not merge the five surrounding workflows:
`current_source_child` authenticates NewProduct/current cohort and bound artifact,
`available_source_dependency` acquires permitted support and can return Unavailable,
and metadata authentication is intentionally nominal. Preserve each owner's
additional checks and typed failures around the common primitive. New helper
names are proposals. Use the actual backing types (including the existing
`SourceGroupMap`); do not require a new parallel group representation.

Carry `SourceDemandPolicy` through failure construction too: an executable
missing-owner refusal retains its requested ordinal, while nominal metadata
lookup does not assert executable demand. Wire-receipt syntax validation and
normalized lookup may apply different checks, but each must consume one exact
selected result without walking the candidates again. Preserve syntax-before-
permission refusal for that selected backing. The different-version RetainedCore
miss distinction is recorded explicitly in the
[Wave-1 repair review](../../reviews/astra/wave-1-repair-response.md).
Delete the unused owned-result `CertifiedSourceSelection::target_original`
selector and migrate its tests to the coupled target result. This does not delete
`NativeTransportAvailability::target_original`, which only lends an entry from
one already-issued row.

The Home query also retains version: `target_prior_produced_group` currently
passes `Some(&product.owner().module_version)` alongside `Home { ordinal }`
(`certified_products.rs:6496–6505`). Removing outer positional parameters must
not discard that constraint. The lower `select_prior` still receives its receipt
iterator and `InventoryOperation` budget (`declaration_context.rs:1314–1350`);
self-contained query is not permission to lose operation charging or choose a
broader candidate set. Preserve the existing typed mismatch on missing historical
version; a new error type is unnecessary solely to rename it.
See [Astra round 6](../../reviews/astra/round-6-type-contract-review.md).

`SelectedPriorProduct` privately retains one selected
`CompletedNativeProductAvailability` reference (plus `index(&self) -> usize` for
`HomeMembership::PriorProgram { product_index }` at `certified_products.rs:505`).
Its `member()`/`product()`/`index()` accessors return the owner/member, receipt,
and index from that SAME selection without searching again. At this base there
is no `SourceSelectionMember` type: use the actual `CachedHomeOwner`/receipt
contract rather than inventing an unbound member token. Do not duplicate stored
owner facts that can be derived from the selected receipt. `owner()` is derived
from the selected backing. The result's constructors are private to validated
resolution; callers cannot pair an unrelated owner with `prior: None/Some`.
The exact representation is reviewed before dispatch; an opaque equivalent is
acceptable if it retains the same selected evidence and prevents re-selection.

**Eliminate the `exact_source_owner_with_demand` double-lookup (`ARGON-R3-01`):**
At `certified_products.rs:7315–7385`, `exact_source_owner_with_demand` currently
calls `prior_program_product(...)` at line `7341` and returns a bare
`&CachedHomeOwner`. The proposed selector migration must not preserve that loss, forcing
all four callers (`available_source_dependency:5093`, `target_source_group:6428`,
`resolve_receipt_owner_with_validation:9045`, `authenticate_source_receipt_metadata:9153`)
to call `select_prior_product` a second time on the next line. Change
`exact_source_owner_with_demand`, `receipt_source_owner_with_demand`,
`receipt_source_nominal_member`, and `nominal_source_owner` to return
`ResolvedSourceOwner<'a>` so every caller consumes the same exact resolution.

Preserve the selected-origin distinction: the first branch currently resolves
`self.modules.native` (7315–7339), whose `ReceiptNativeState` includes
`CompletedPrior` as well as Input/PendingCurrent/CompletedCurrent (5648 onward).
The final branch resolves `private_advertised.receipt_original` (7363–7385).
Neither branch may discard its selected evidence and search a broad prior list
again. This result is a borrowed view of the existing selection, not a second
provenance classifier. Document current/prior precedence and competing-issuer
refusal from the issuing owner; do not silently change it in a convenience lookup.

The lower CompletedNativeProductAvailability::select_prior requires an explicit
reference. Source queries carry version, original_ordinal and binder from
ReceiptImportOwner::Source; Home queries carry their authenticated ordinal and
any supplied module-version constraint.
Version=None, where the existing current-stage contract permits it, is distinct
from reference=None, which is removed. Keep `SourceDemandPolicy` separate from the query's mandatory group/binder
identity; a metadata query does not select Full execution.

## Callers and deletion

`SourceReceiptQuery` is a request, not authority. Its whole-import constructor
preserves all coordinates; only validated resolution constructs the opaque
`ResolvedSourceOwner`. Consumers cannot combine an owner from one result with
backing from another. Review privacy/exports with an actual downstream caller,
then test crossed issued versions/binders through resolution and linkage.
Variant-only dispatch and forwarding an entire Source import are valid uses of
`..`; forbid lossy query construction at its owner API, not wildcard syntax in
unrelated match arms. Task 3.4's source scan is not a proof of query completeness.

Migrate available_source_dependency, nominal_source_owner,
current_source_child, authenticate_source_receipt_metadata, normalized Source
import resolution, target/Home consumers and declaration-context selection to the
coupled result. `PriorNativeProductReference::Target` does not exist at this base;
do not invent a migration from that variant.

Resolved historical-edge vs current-namespace lookup contract (`ARGON-R4-01` in [Argon round 4](../../reviews/argon/round-4-response.md); `ARGON-R4-02` and `ARGON-R4-03` retracted):
1. **Current-namespace selection vs versioned historical receipt edge (`certified_products.rs:7315–7385`)**:
   `exact_source_owner_with_demand` serves both current-namespace lookups (`version: None` or matching current version) and historical receipt edge authentication (`authenticate_source_receipt_metadata` at `9142–9160`, `resolve_receipt_owner_with_validation` at `9045`, `target_source_entry` at `6428`, `available_source_dependency` at `5095`, `current_source_child` at `5297`), where a cached/inherited original carries its own `ReceiptImportOwner::Source { unit, module, module_version: Some(req_v), original_ordinal, binder }` while `self.modules` selects a newer version `selected.owner.module_version != req_v`.
   - **Branch A — Unversioned or version-matching current selection (`version.is_none() || version == Some(&selected.owner.module_version)`)**:
     `selected` in `self.modules` is authoritative. If `demand == SourceDemandPolicy::ExecutableGroupDemand` and `!selected.state.permits(query.ordinal)`, **immediately refuse with `Err(CertificationError::OriginalAvailability { .. })`** — never fall through to historical custody when the selected version matches!
   - **Branch B — Version-mismatched historical edge (`version == Some(req_v)` where `req_v != &selected.owner.module_version`, or `(unit, module)` is absent from `self.modules`)**:
     For an explicit requested version, consult the exact prior/advertised
     selectors with that version, ordinal and binder, preserving their issuer
     and permission refusals. If current selection is absent and the query is
     unversioned, preserve the existing explicit no-current selection branch;
     do not refer to an undefined `req_v`. This required-owner operation returns
     a typed refusal when no authenticated owner exists, never `Ok(None)`.
     Optionality belongs only to wrappers whose existing contracts are optional
     (for example `current_source_child` below), not to exact authentication.
   - **In `current_source_child` (`5278–5306`)**:
     Matching `ResolvedSourceOwner::Prior(_)` or `ResolvedSourceOwner::Advertised(_)` returns `Ok(None)` because inherited historical sources retain their already-sealed dependency proof.
2. **`ARGON-R4-02` and `ARGON-R4-03` retracted**:
   `retain_consulted_prior_sources` (`5897`) already passes `module_version` in `PriorNativeProductReference::Source` and `original_owner()` compares the full `CachedHomeOwner`; `ProgramSourceSupport::append_fragment` (`declaration_context.rs:9514`) already runs `checked_program_extension` first. Preserve exact selection and competing-issuer refusal without chronological "latest wins" policies.

Retain competing-issuer refusal and bounded operation charges. Passive historical
receipts coexist until the exact query selects; list order must not choose an issuer.

Delete prior_nominal_member, prior_program_product, test-only receipt_source_member
and any temporary prior_nominal_product wrapper from paused WIP. Do not add a
boolean wrapper swallowing a CertResult or searching again.

```sh
rg -n 'prior_nominal_member|prior_program_product\(|prior_nominal_product|receipt_source_member\(' tidepool/toolchain/src
rg -n 'reference: Option<.*PriorNativeProductReference' tidepool/toolchain/src
```

Both searches must have zero implementation matches. Review each remaining
select_prior call for exact reference and every prior_program_products traversal
for legitimate custody enumeration versus a hidden selection bypass.

## Executable gate

```sh
swarm-build just test-lib tidepool-toolchain --exact certified_products::tests::prior_native_nominal_queries_preserve_disjoint_history_and_refuse_competing_proofs --expected-count 1
swarm-build just test-lib tidepool-toolchain --exact certified_products::tests::original_binding_receipts_require_selected_pair_symbol_and_permission --expected-count 1
```

Strengthen the first through actual dependency/nominal-source consumers, not only
the selector. Construct real issued products with same module/version but disjoint
groups, repeated same-issuance references and competing same-query issuers.
Prove fixture premises before asserting selection/refusal. Cover wrong binder,
ordinal, version and reordered custody. Removing the exact reference must cause
the control to fail for its intended reason. Task 3.1 adds real certified linkage.
Also cover a selected `CompletedPrior` row absent from the broad prior collection,
and a selected current/input row alongside a same-nominal-owner passive receipt.
The consumer must use the selected physical issuer or refuse under the explicit
contract; it must not switch because a second search finds another receipt.

Root WIP in tidepool-persona-world-20261026 is uncompiled and still leaves a
lookup wrapper; inspect its diff but do not accept it as this task's completion.

