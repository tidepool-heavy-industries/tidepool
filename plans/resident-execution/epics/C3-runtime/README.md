# C3 · Install the acquired closure and settle the item

Keep values, native instances, effects and binding publication in Rust.
Start with today's linked target. Join C1 for partial body issuance and C2
for ordered successors. Work under `tidepool/runtime/src/session`.

## First joined case

```sh
swarm-build --disk-growth-gib 3 -- just --set native_profile production test-native //tidepool/runtime:runtime_staged_world_first_demands_test \
  --exact session::turn::scaling_tests::typed_segment_tests::staged_world_acceptance::declarations_precede_first_native_demands_and_display_without_replaying_effects \
  --expected-count 1
```

`staged_world_acceptance_tests.rs` currently requires both helper bodies
in the initial carrier. Preserve this as baseline evidence. When B3 and C1
switch together, assert the independent expected materialization sequence
for this fixture. A helper without a publication obligation should first
appear at its demanding stage. In all versions check the acquired occurrences
for `carrierBaseline` at item 2 and `lateCarrierTextLength` at item 4,
including package slot order. Preserve TYPE and lexical checks. Preparation
runs no effects. Execution produces `[11, 12, 13, 9, 50]`, the next consumer
adds 51, and publication then cold consumption add 52 and 53. Lost heap
bindings stay absent on restart.

## Trace before changing installation

1. Follow `resident.rs::admit_turn_code_with_images_in` into
   `prepared/closed.rs::NativeInstantiationPlan::prepare_code`. The plan
   already consumes `LinkedNativeTarget` and groups images by code ID.
   Count actual acquired occurrences, distinct code IDs, registry hits,
   literal imports, apply-support visits and fresh compilations separately.
   Compare a first install, a repeated dependency and identical code from
   different source domains.
2. If repeated image planning is material, extend the existing image owner
   to retain the immutable dependency projection with its literal producers
   and apply support. Preserve each target's own imports and grants.
   A shared image cannot lend a Current source, package receipt, site table,
   retained handle or mutable instance. Preserve original program facts
   and dependency instances within their live domain. Invocation targets
   stay fresh. Keep `PreparedEngine::install_native_turn` checks for live
   retained generations and slot permits under final admission.
3. Follow the actual `CheckedWorldSuccessor` through
   `admission.rs::prepare_checked_snapshot`, `PreparedCheckedSnapshot::commit`
   and the declaration path. Retain the source and target leases, exact
   context and inspection World together. Exercise promotion in
   `persistent.rs` and cold attachment via `recovery_hydration.rs`.
   Request a previously unmaterialized helper first after restart with
   matched retained compiler inputs. Refuse missing interface-only inputs
   even when every native body is present.

## Exit and escalation

Cross a source owner for identical code, expire a generation, intervene
between slot resolution and install, and cancel after an observable effect.
Require typed refusal, unchanged unpublished bindings, no repeated effect
and a successful independent retry where allowed. Compare rendered output,
constructor metadata and later consumers with the baseline. If only issuer
work grows with unrelated inventory, send C1 or C2 the trace and retain the
existing installer. A runtime rewrite needs a measured cost on the actual
selected closure. Report wall time, peak memory and native image bytes
alongside the structural counts.
