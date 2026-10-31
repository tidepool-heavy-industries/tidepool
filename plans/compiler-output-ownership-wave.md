# Compiler output ownership and evidence cleanup

Base: `b4dbef1b8cd8008e1753feacf404905139b00561`; its qualified runtime is
`2173dd76da63c03b6f1f70b9b81dc0918ad6b1df`.
Evidence: `/srv/swarm/evidence/inanna/compiler-output-ownership-wave-20261030`.

## Accepted changes

1. Completed output owns closure construction. Move the two production operations
   onto `IssuedOriginalOutput`, preserving produced-subset publication versus
   complete authored native demand. Consume pending selection during physical
   cohort issuance. Keep item support distinct from physical cohort identity,
   and retain authenticated recovery ingress. Remove independently supplied
   selection/view completed-output APIs. Split shared availability validation
   from request-only candidate index construction; preserve qualification and
   permission-merge order. Qualification elision is not part of this wave.
2. Issue `AuthoredCompilation` directly at successful authored compilation, with
   mandatory output, canonical producer and shared completed-source evidence;
   exact-source admission remains optional. Borrow the graph from that evidence.
   Propagate authored revalidation failure through `source_evidence_failure`
   inside the existing failure-retention boundary. Preserve other policies and
   actual source/owner/generation/dependency/refusal checks.
3. Give affected fixture issuances private owners and explicit same-issuance,
   equivalent-wrapper and independent-equal-record relationships. Extend the
   existing independent history model; do not manufacture physical authority
   for recovered support or preserve deleted APIs under `cfg(test)`.
4. Compare Haskell dependency evidence structurally. Preserve receipt bytes and
   selected-row equality. Test paired structural/renderer equivalence across
   changed fields, ordered lists, duplicates, constructors and escaped strings.

## Work ownership

- Production: `tidepool-completed-output-owner-20261030` (Rust issuer, consumers
  and essential API migrations).
- Fixtures: `tidepool-output-fixture-owner-20261030` (private fixture construction
  and history properties, coordinated with production API changes).
- Equality: `tidepool-source-evidence-equality-20261030` (Haskell equality and
  the existing source-boot test suite).
- Root owns joined source review, integration, production qualification and
  evidence. Independent review covers concrete candidates and joined consumers.

## Acceptance

Compile changed production and test consumers early; run counted focused tests
through the pinned admitted commands. Exercise World and ordinary authored
consumers, item-prefix isolation, TYPE-only inputs, partial/empty/Full native
availability, historical dependencies, competing issuers, probe-backedge refusal,
source drift, malformed evidence and refusal cleanup. Recovery must succeed
directly before narrowing can repair custody; verify sibling and final release.
Expected graph facts must come from independent fixture facts or cold admission,
not another invocation of the implementation under test.

After exact-candidate review, build the integrated production runtime and retain
its matched products. Compare the existing three-call Persona history on fresh
baseline and candidate runs: successful publication/display, intentional rejection
without publication, then successful consumption. Retain public receipts, cleanup,
timings, CPU/allocation/memory, exact commands, nonzero execution counts and
artifact identities. No minimum speedup is required; structural deletions and
correctness are required.

## Boundaries

Preserve unrelated integration WIP and the live Persona at
`/srv/swarm/checkouts/LettaPersona-source-core-20261029`, run
`4c2abca9-359d-49b7-b477-d94e8e73277d`, ports 8091/8092.
No supported behavior, compiler wire format or durable format is removed.
Family-census evidence, exact namespace/custody projection and compiler allocation
remain separate research tracks. They do not authorize additional implementation.
