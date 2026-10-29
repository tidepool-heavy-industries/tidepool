# Interactive core development checkpoint

The [scope](README.md) and [delivery gates](execution-waves.md) distinguish early
main publication from local core qualification. This checkpoint shares the
integrated Exomonad/Persona design; the complete interactive core is unqualified.

## Source and runtime identity

Integration branch: `integration/g2-domain-runtime-20261023` in
`/srv/swarm/checkouts/tidepool-domain-runtime-join-20261023`.
The current source checkpoint is `34ad4d08fa8c9254670039df2ba8e2c99da7894c`.
It joins the function-result contract, native command presentation and migrated
fixture/resource consumers. Final joined native build and execution are pending.
The last actual Persona run used production runtime
`f5ad57ab4263678eaf5f95a3df3144d2f6c2bb17`; the notebook and compiler-environment
cohorts below used `d0f1456004bd79d89a4ef7d47d8e22f259f80f0b`.
Those earlier results do not qualify the changed current runtime.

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

At Harness `94ae2fee0a89f5de46a97bc9a35ebe17d025309c`, 85 focused tests passed
with exit 0 using the fast-dev default profile; its production library also built.
The component evidence reports no live provider calls or deployment. Owning lanes
also report 20 tool tests, 44 Haskell tests plus two auxiliary controls, one
installer control and 16 renderer Haskell tests passing on their recorded
candidates. These are component results, not joined production acceptance.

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

Current component receipts are retained in `function-results-harness/final-evidence.json`,
`shared-tools/` and `native-presentation/` under that directory. They retain their
own source, profile, commands and execution counts.

These private paths locate operator evidence; they are not public reproduction
artifacts. Historical receipts remain bound to their original source and profile.
Earlier fast-dev stack failures and the held bootstrap Original-selection
candidate remain unresolved within their original scopes; current startup does
not retroactively qualify them.

## Publication boundary and pending work

At this inspection, canonical GitHub main is
`545d9950e5c3c3940f5b6bf84dfc5d16d6b1a89d`, an ancestor of `34ad4d08fa` with
5,112 additional commits. Fast-forward publication preserves that history; this
bounded checkpoint investigation did not review all intervening commits. Main
has not yet been pushed to this source checkpoint.

The selected dependencies are publicly advertised on their canonical repositories:

- Harness `94ae2fee0a89f5de46a97bc9a35ebe17d025309c` on
  `exomonad-harness` branch `delivery/persona-function-results-20261029`.
- Shared workspace `c8cc39f7bf6d05c60af9ed19ea94e6da9340cd84` on
  `exomonad-default-workspace` branch `delivery/persona-reliability-20261029`;
  the gitlink and generated source descriptor agree.

The active wave's direct function arguments, owner-settled refusals, bounded
native command presentation and fixture/resource migrations are joined in source.
Scoped source review and component checks are clear; joined production build,
declared-family execution and actual workflow qualification remain pending.
Early main publication requires the joined refusal, subsequent-call and
cancellation controls. Recheck exact dependency pins, candidate containment and
fresh canonical main ancestry before publication; cached integration status alone
does not establish remote freshness or candidate inclusion.

The full coding/helper/reload task, deterministic 100-command history, strict
same-run restart and observed normal stop remain local core acceptance gates.
Preserve exact effects and never replay uncertain work. Broader historical
matrices and portable release qualification remain deferred.
