# Independent implementation dispatch

The coordinator resumed the two parcels below on 2026-10-27. This supersedes
their historical Draft/pause text, not their accepted contracts. The
[wave ordering](execution-waves.md) still controls dependencies and review.
Task 1.3 remains paused; its uncommitted Revision 5 is under review.

## Sources and ownership

Dispatch integration base: `731e8c317670005668e6859082dda4b7c7edf57c` on
`integration/g2-domain-runtime-20261023`. Accepted contracts were originally
committed at `331c7ad23745662803a35000eacf1f0753d9cbdd` and refined by the
subsequent committed reviews. Uncommitted Argon files are not dispatch authority.

| Assignment | Model / agent | Checkout, base and owned boundary |
|---|---|---|
| [2.1.2 child transport](epic-2-private-execution-lifecycle/task-2.1-runtime-checked-return/subtask-2.1.2-child-borrow-transport/SUBTASK.md) | Sol high, `wave2_child_transport` | `tidepool-g3-w2-child-transport-20261027`; merged base `e558ef5b6c9151d33c1722e69dde1a2b51d3b7f9` joins the dispatch base with exact prerequisite `c224c6de0ad3361d8c5d245cab22c23c8dd589d2`. Runtime child authority and actual Scope/Green actor callers, with associated tests. No cleanup-state redesign. |
| Runtime adversarial review | Astra high, `wave2_runtime_review` | Read-only review of that exact worker source. Root retains acceptance and integration decisions. |
| [3.3.1 qualification policy](epic-3-verification-and-qualification/task-3.3-hosted-persona-qualification/subtask-3.3.1-frozen-cohort-contract/SUBTASK.md) | Sol high, `wave2_qualification_contract` | `tidepool-g3-w2-qualification-20261027` at dispatch base. Owns `build/package/qualification.py` and `scripts/tests/test_native_bundle_qualification.py`. Existing executable selectors only; new reload-history registration remains dependent on its real test. |
| R1 fallback audit | Existing reviewer, `wave1_compiler_oracle` | Read-only at dispatch base. Trace `current_module_interface` through issuer and downstream authentication before classifying fallback as a defect. One adjacent path only if it reuses the same context. |

All checkout names above are beneath `/srv/swarm/checkouts/`. Workers retain
their own Git/index/output ownership. Parent integration does not change during
worker setup. No hosted qualification is dispatched.

## First review boundary

Each implementer must send the first concrete interface diff and one real
issuer-to-consumer path before broad migration. Runtime review checks affine
root completion versus borrowed child identity, both nesting orders, the
Green parent-completed drive window, and refusal before consuming a hole.
Qualification review checks the actual runner and per-case receipt schema,
missing evidence refusal, and a single aggregate used for acceptance/reporting.

At each checkpoint the coordinator records answers to four questions:

1. Which invariant now has one owner, and which real consumer uses it?
2. Which competing routes disappeared, and what migration remains?
3. Which executed control distinguishes success from the relevant refusal,
   partial effect or stale handle, and what is still untested?
4. What exact base/tip, artifacts, commands, counts and evidence support acceptance?

The qualification first diff was reviewed through `_run_cohort`: it moves the
existing process aggregate before behavioral/measurement acceptance and reuses
it in reporting. That boundary is accepted for remaining cohort migration and
paired receipt tests. Runtime's first interface is still pending. No execution
results or parcel acceptance are claimed. Compilation, component execution,
joined review and frozen qualification remain separate claims.

## Held work and evidence

Task 1.3 awaits three narrow contract corrections: preference authority must
come from admitted homes rather than the whole HPT; product lookup must preserve
verified alias selection and captured bytes; phase transitions must carry
updated authority without restoring stale environments. Its latest candidate
remains `90d1e84d41b0f089c26bc1b09502a74ede4ea1d5`, unmerged. No further compiler
migration or actor cleanup parcel is dispatched here.

Buttressing proposals remain audit leads. Earlier review found that optional
display unavailability comes from immutable evidence, not failed storage reads,
and reviewed hex paths had admission guards. New reports must distinguish a
confirmed counterexample, an intentional exception and an untested boundary.

Evidence root: `/srv/swarm/evidence/inanna/g3-wave2-20261027/`, with
`child-transport/`, `runtime-review/`, `qualification/` and
`buttressing-r1-review.md`. Initial worker storage observation was about 111 GiB
available on `/srv/build`. The qualification worker reports that the installed
launcher does not implement the staged `--disk-growth-gib` switch; no reservation
refusal has been observed. Source work can proceed. Verify the installed
admission contract and measured growth before large builds; do not infer support
for staged resource switches. A refused build stays an explicit test gap.

Dispatch documentation checks: all 34 local links in the three changed plan files
resolve and `git diff --check` passes. `scripts/integration-status.py --strict`
reports `local_main_missing` (exit 1); Harness pins agree. No branch or remote
tracking state was changed to silence that status finding.
