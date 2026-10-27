# Argon review notes

Write detailed reviews here, referring to task IDs and exact source/candidate.

- [Round 2 response and contract resolutions](round-2-response.md): resolves `R2-01` through `R2-09` and records `ARGON-R3-01` through `ARGON-R3-07`.
- [Round 3 response: `A3-01`–`A3-09` resolutions and cross-stack whack-a-mole audit](round-3-response.md): resolves Astra's `A3-01` through `A3-09` with exact source-verified protocols/signatures and records newly uncovered cross-stack traps `ARGON-R4-01` through `ARGON-R4-12`.
- [Round 4 response: `A4-01`–`A4-05` interface resolutions and `R4` reconciliation](round-4-response.md): reconciles `ARGON-R4-01`–`ARGON-R4-12` against `c07fc9f467` and resolves Astra's five concrete Wave-0 refinements (`A4-01` through `A4-05`).
- [Round 5 cross-check: `A5-01`–`A5-04` verification and Wave-0 sign-off](round-5-crosscheck.md): verifies Astra's four Round-5 contract corrections (`A5-01` through `A5-04`) and completes the bounded peer cross-check on `A5-03` (`Arc<RunningCheckedItem>` + nested `ChildBorrowKind`) and `A5-04` (retry-safe `&mut RuntimeScopeDisposal` + post-reap `private_mount_owner()` check).
- [Round 6 handover: domain newtypes, edge parsing, and mechanical anti-jank gates (`ARGON-R6-01`–`ARGON-R6-04`)](round-6-type-hygiene-and-anti-jank.md): replaces raw coordinate tuples, positional `Text`/`String` fields, interior string splitting/packing, boolean blindness, and dummy closure/option state across the Epic 1–3 modules and specifies `scripts/check-g3-anti-jank.py`.
- [Round 6 cross-check: verification and sign-off on `R6-01`–`R6-04`](round-6-crosscheck.md): verifies Astra's Round-6 payload/lifecycle corrections (`NativeInputRow`, `EmittedModuleSeals`, `BashQuoteAuthority`, `PriorNativeProductReference::Home` version, `CapturedCheckpointScope`, `HostInputCustody` `accept()`, `ReadyBlockObservation`) and supplies the 4-row rule table (`G3-C01`–`G3-C04`) for Task 3.4 (`scripts/check-g3-contracts.py`).
- [Round 7 cross-check: verification and sign-off on `A7-01`–`A7-05`](round-7-crosscheck.md): verifies Astra's Round-7 structural correctness enforcement (`A7-01`–`A7-05`), answers the bounded oracle/observation questions for Subtasks 3.1.1 and 3.2.1, and confirms the `G3-C03` wildcard narrowing and ignored-test native runner routes against `c07fc9f467`.

