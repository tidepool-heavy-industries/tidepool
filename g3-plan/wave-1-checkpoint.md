# Interactive core development checkpoint

The [scope](README.md) and [delivery gates](execution-waves.md) distinguish early
main publication from local core qualification. This checkpoint shares the
integrated Exomonad/Persona design; the complete interactive core is unqualified.

## Source and runtime identity

Integration branch: `integration/g2-domain-runtime-20261023` in
`/srv/swarm/checkouts/tidepool-domain-runtime-join-20261023`.
Reviewed runtime repairs reach `f5ad57ab4263678eaf5f95a3df3144d2f6c2bb17`.
Joined test/fixture follow-ups reach `d0f1456004bd79d89a4ef7d47d8e22f259f80f0b`.
The actual Persona run below used the production runtime at `f5ad57ab42`;
the later joined notebook cohort used `d0f1456004`.

Fresh runs capture source and compile automatically. Same-run reopening verifies
retained runtime/compiler/source inputs. Prepared catalog/workspace deployment is
removed; portable delivery is deferred. Ordinary commands return IDs without
automatic Job bindings; pruning uses canonical result references, and TYPE
projection carries physical backing. These changes are integrated, while their
complete workflow and growth qualification remains open.

## Executed evidence

At `f5ad57ab42`, the production local runtime and actor/host/runtime/toolchain test
binaries built successfully. Building these binaries establishes compilation,
not execution. Public Persona checking then compiled the selected modules and
AgentSpec profiles, and fresh init reached embedded readiness for root `1@1` with
DeepSeek Flash/high in run `0cc7576d-2ed2-4cc0-85db-c10ad7767874`.

The live task settled 21 Bash calls with zero automatic notebook bindings.
Provider call 22 supplied malformed outer installed-tool input and terminated the
actor. This was not completion of the requested source-editing task: no completed
coding change, typed helper review or reload workflow is claimed. Normal stop
completed with retained host/compiler cleanup evidence. No 100-command soak,
sustained descriptor-growth result or same-run restart qualification is claimed.

At `d0f1456004`, the production
`//exomonad/actor:actor_notebook_contract_tests` selection executed **5/5**, with
zero failures and exit 0. Each case confirmed compiler and process cleanup. Its
report explicitly leaves separate hosted-runtime cleanup observation unclaimed.
This component result does not qualify the live Persona workflow.

The two pending compiler-environment controls also pass at `d0f1456004`, including
the final tmux argv-order fixture correction. Both executed through the production
host test target; the report is in
`compiler-environment/joined-d0-closeout` under the evidence directory below.

Private operator evidence is retained under
`/srv/swarm/evidence/inanna/persona-reliability-wave-20261029`:

- `implementation-handoff.json`, `joined-production-build.log`,
  `persona-public-check.log` and `persona-init.log` retain runtime/source and
  initial admission evidence.
- `startup-observer/live-first-failure/first-failure-summary.json`,
  `observed-task-progress.json` and `exact-call-effect-ledger-events.json` retain
  call correlation and completed effects.
- `persona-failed-run-stop.log` and
  `startup-observer/live-first-failure/after-normal-stop.json` retain shutdown.
- `joined-production/actor-d0f1456004bd-20261029T181908Z/01-summary.json` retains
  the exact notebook command, source, counts, artifacts and per-case reports.

These private paths locate operator evidence; they are not public reproduction
artifacts. Historical receipts remain bound to their original source and profile.
Earlier fast-dev stack failures and the held bootstrap Original-selection
candidate remain unresolved within their original scopes; current startup does
not retroactively qualify them.

## Publication boundary and pending work

At the publication investigation, canonical GitHub main was
`545d9950e5c3c3940f5b6bf84dfc5d16d6b1a89d`, an ancestor of `d0f1456004` with 5,079
additional commits. Fast-forward publication preserves that history; this bounded
checkpoint investigation did not review all intervening commits.

Harness pin `1893773e14b02b3015d99ba63114decfd3223949` is publicly advertised on
`fix/compaction-qualified-model-input-20261019`. Shared-workspace pin
`c72b1a8f134811c0cb6d115ff62d7a789b2924c1` matches the gitlink and generated source
descriptor. That exact dependency is now published on the canonical
`exomonad-default-workspace` repository's `delivery/persona-reliability-20261029`
branch. The active implementation changes both dependencies; publish their final
reviewed revisions and recheck matched pins before pushing Tidepool main.

The active reliability wave replaces the outer tool envelope with direct function
arguments and owner-settled refusals, bounds native command presentation, and
consolidates fixture preparation and test resources. Candidate component checks
pass; these changes are not yet joined or qualified as one runtime. Early main
publication requires the joined refusal, subsequent-call and cancellation checks.
The full coding/helper/reload task, deterministic 100-command history, strict
same-run restart and observed normal stop remain local core acceptance gates.
Preserve exact effects and never replay uncertain work. Broader historical
matrices and portable release qualification remain deferred.
