# Typed build and test delivery

## Current scope

The typed build/test migration remains open until its retained consumers satisfy
the migration gate below. Current local execution uses the source-backed runtime
in [the package guide](../build/package/README.md). Fresh runs capture and compile
workspace source; same-run reopening verifies retained inputs. Prepared catalog
and prepared workspace deployment have been removed. Portable shipping, frozen
bundles and the former M1-M3 release campaign are deferred; their retired commands
and descriptors are not prerequisites for local startup or main publication.

The [interactive core gates](../g3-plan/execution-waves.md) own current local
acceptance. The [checkpoint](../g3-plan/wave-1-checkpoint.md) separates integrated
source, compilation, counted execution and the actual Persona workflow. An early
main development checkpoint may share in-progress source before local core
acceptance. It must state its gaps, publish exact dependency pins and preserve
reviewable history; it does not receive an acceptance tag.

## Current local gates

Build and test through the owning declared targets, with one matched production
runtime/compiler/source/asset contract. Execute focused checks through their real
consumers and retain nonzero counts, source/artifact identities, commands, reports
and cleanup. Passing component cases do not establish joined workflow acceptance.

The local gate includes public Persona checking/startup, a deterministic
100-command history, actual coding with memory/file effects, typed helper
request/reply/retirement, source reload, failed-cell continuation, strict same-run
restart and observed shutdown. The current reliability plan and core gates own
repair order; this migration plan does not add a second launch or qualification
framework.

Preserve exact custody separately from executable compiler selection. Historical
dependencies may remain retained without becoming current demand. Carry issued
original dependency selection through recipe publication and source checkpoints;
explicit reload inspects current source. Retain genuine ambiguity refusals and
version incompatible durable selections rather than reconstructing authority.
Use production-history properties for projection, joins, reuse, recovery and
refusal. A repeated compile or shared encoder/decoder round trip is insufficient.

Documentation examples and authored workflows run through ordinary workers.
Keep startup/request/reply, actor reuse, routing, notebook and Jev controls
independently selectable. Preserve the complete sequential workflow where it
proves a relationship that focused cases cannot; avoid registering both the full
recipe and every focused recipe in default workspace checks.

## Full migration gate

Close these obligations on the joined revision with reproducible evidence:

- Execute the canonical actor/host/runtime families on the joined revision.
  Script checks and generated graphs do not establish Rust discovery coverage.
  Preserve discovered ordinary/manual/support counts and execute representative
  compiler, refusal and native cancellation histories through fixed resources.
- Every retained suite has an authoritative discovery/execution owner and nonzero
  counted execution where applicable. Positive fixtures use typed, generated or
  production issuers; test-only authority factories and mutable fixture caches
  cannot substitute for production ownership.
- Harness runtime, generated schemas, browser assets and Tidepool pins match.
  Generated artifacts have declared producers/consumers. Fixture edits rebuild
  their producers and affected tests without unrelated relinks; Rust test edits
  do not regenerate unchanged fixtures.
- Remove superseded generators, fixture registries, compatibility routes and
  runner policies after migrating their consumers. Preserve meaningful refusal
  cases and strict missing-authority behavior.
- Declared actions do not depend on ambient compiler daemons, mutable source
  writes or undeclared inputs. Run relevant joined acceptance, retaining exact
  source/artifact hashes, commands, counts, exit statuses and logs.

## Deferred measurement and portable delivery

[Compiler and harness reuse delivery](compiler-harness-reuse.md) retains the
performance hypotheses. Cold/warm comparisons, allocation/GC, artifact sizes,
actual scheduling grants and worker RSS require matched workloads and source/
profile identity. Separate compilation, provider/Harness latency and cleanup;
missing observation is not zero, and structural savings are not measured speedups.
These measurements do not delay the early main checkpoint.

Any future portable release needs a newly reviewed packaging and consumer
contract for the capabilities then supported. Historical frozen-bundle acceptance
is bound to its original artifact and cannot qualify current local products.
Do not revive removed prepared-catalog mechanisms to satisfy obsolete gates.

Follow [the build guide](../docs/swarm-builds.md) and
[contributor verification rules](../AGENTS.md). Use pinned inputs and admitted
builds. Admit independent work from measured aggregate memory and scratch
headroom, coordinating actual output/configuration conflicts. Record exact pending
commands and concrete blockers when deferring checks. Source-only work remains
unqualified until the relevant checks execute.
