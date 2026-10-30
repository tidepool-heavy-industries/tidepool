# Incremental Persona ownership and performance

## Delivery contract

Implement from `1ea65230dc0ec05851fedbb1ae470a5a633007f7`. Remove work with no
consumer, preserve already-issued immutable facts across consumers, and prove
structural savings as well as semantic correctness. Tenfold improvement is an
ambition, not an acceptance threshold. Failed cells remain unpublished; explicit
bindings, display, effects, whole-cell checking, cancellation, exact native
ownership and cold authentication keep their existing contracts.

Preserve unrelated integration WIP. Do not access or change the live Persona
workspace `/srv/swarm/checkouts/LettaPersona-source-core-20261029`, run
`4c2abca9-359d-49b7-b477-d94e8e73277d`, or ports 8091/8092. Performance histories
use the separate diagnostics workspace and fresh run/session identities.

## Implementation owners

### Expressions

Typecheck and classify original expressions before lowering pure expressions to
an unforced unit result and effectful expressions to execute once and discard
their payload. Preserve closed-type, native-IO and effect-row refusals. Seal
exactly zero binders; delete expression capture names, value generations,
SessionVarIds, Val interfaces, private result bindings and expression-only
observation bookkeeping. Preserve alias dependency ownership.

Expressions have a generation-free closed placement variant. Derive generations
from placement rather than storing independent optional generations. Enrich the
existing cell-admission allocation with a private UUID-v4 identity (workspace
uuid dependency), frame it into a bumped admission digest, and retain Arc identity
and one-shot issuance. Bump affected matched Rust/Haskell transport, typed-plan
and item-receipt formats; reject old forms. Durable recovery formats do not change.

Use existing zero-binding completion with native-original, typed-entry, site,
source and ordered successor validation. Skip value-support construction when
there is no produced interface. Callback validity is unchanged: parent completion
is not terminal private cleanup.

### Native support

Carry already-complete merge custody into SupportDraft without folding acquired
closures into it again. Narrowing constructors retain their necessary custody
restoration. Fuse value-output and template support assembly into one closed
result under the existing owner, removing the intermediate production support
and merge route. Preserve the advanced value-context issuer and frozen original
template/instance issuer separately. Reuse exact row reconciliation, selections,
offer/availability rules and distinct live acquisition owners. Keep the result's
payload custody narrow; do not retain whole parent contexts to avoid rebuilding.

### Compiler phases

In both prepared-output loops, classify admitted candidates/canonical originals
before beforeModule. Passive observations use retained owners. Residual memo
reuse and genuine Make/frontend paths retain their hooks and SOURCE/boot knots.
Preserve freshness, certification, executable validity and completion admission.
Count passive observations and actual phase preparations separately.

### Recovery

ExactContextSnapshot has one nonoptional PublicationNativeFacts owner and
read-only native-map accessors, including a closed empty owner. Materialization
adopts its encoded map receipts and verified reachable blocks. Delta transfer is
allowed only against the actual admitted previous receipt; otherwise stage the
required frontier. Factor the existing frontier transfer without requiring the
top native descriptor when only context map roots are referenced. Unchanged
contexts still do zero materialization work. Keep cold reconstruction/canonical
verification and the durable format unchanged.

For a first declaration, use the actual inherited Stored initial-context receipt
after existing store-owner/domain/lineage/receipt checks. This is a serialization
baseline, not declaration ancestry. Preserve the current declaration-node route
for nonzero tips. No bulk-store redesign, pending-read bypass or relaxed join
reuse is included.

### Diagnostics

Use existing INFO summaries for timing comparisons. Add bounded aggregate phases
around compiler completion/source evidence, World projection, captures/signatures,
certification/materialization, encoding/write/hash and final receipt production;
separate callback waits from local work. Declaration operations distinguish setup,
body, fully evaluated receipt encoding, write and release. Preserve typed outcomes
and nesting. Add structural counters at existing owners; no per-block log stream
or new telemetry owner is needed. Retain complete qualification child stderr as
a private artifact with count/hash and bounded tail, preserving primary/cleanup/
diagnostic-publication failures separately.

## Structural and semantic gates

- Expressions produce no value generations, interfaces, capture binders, result
  bindings or retained result roots. Cover pure/effectful bottoms, exactly-once
  effects, failures, mixed cell order, whole-cell refusal, suspend/resume, display,
  allowed callback lifetime and cleanup refusal.
- Identical expression-only input re-admitted in the same subject has a fresh
  admission identity; clones retain it. Cross-allocation receipts and duplicate
  consumption refuse; invalid slots do not consume issuance.
- Fused capture has one final support close; complete merges have no repeated
  custody fold. Compare against general-composition/raw-graph oracles across
  overlapping/distinct issuers, equal bytes with different bindings, repeated and
  distinct acquisitions, narrow/merge/narrow, TYPE/empty choices, altered proofs,
  missing payloads and release of unrelated sibling payload custody.
- Passive compiler observations do not enter frontend preparation. Cover fresh
  class/family/value importers, ordinary memo reuse, SOURCE/boot backedges,
  changed-source refusal, dependency failure and cancellation.
- Recovery does not re-encode owned native maps downstream. Unchanged contexts
  stage nothing. Exercise initial context -> first declaration -> public join ->
  unchanged -> one change -> cold reopen, including overlapping contexts,
  foreign/reopened/replaced stores, abandoned installation and corrupt/missing
  blocks. Compare canonical roots and recovered semantics with cold oracles.
- Diagnostics retain outcomes and fatal stderr tails after noisy output; test
  error, early-exit, panic and child reaping. Structural tests do not depend on
  logging being enabled.

Compile affected production and test targets early through pinned admitted
entrypoints; execute focused nonzero Rust/Haskell cases and affected fixtures.
Integrate incrementally and independently review shared capture/sealing consumers.
Update owning work-map/profiling/expression guidance, removing superseded advice.

## Measurement and release

First replay the unchanged producer using INFO timing summaries, retaining the
same three-call history and startup procedure. Existing case helpers and inputs
are under `/srv/swarm/evidence/inanna/persona-perf-review-20261030/`.
Use fresh evidence/session/operation identities and no extra warmup calls or RTS
override. Preserve full logs and 1 Hz process sampling. The first INFO baseline
also measures perturbation against the prior DEBUG trial.

Complete two interleaved baseline/candidate pairs with matched profiles/settings,
each running success import/bind/display, deliberate type rejection, then valid
consumer. Record exact binaries/source, inputs, semantic outcomes, wall/CPU,
allocation/GC, work counters, RSS, cgroup peaks, trace volume and all cleanup
outcomes. Startup is reported separately. Do not sum nested intervals or infer
percentiles from these trials. Repeat only to resolve disagreement or a failure.

Deliver a reviewed joined commit and matched run-owned bundle, focused test and
fixture evidence, structural deletion results, measured ranges and remaining
ranked uncertainties. Consistent regressions require investigation before
qualification. Broader import-base redesign and declaration-projection reuse
remain separate decisions based on the resulting evidence.
