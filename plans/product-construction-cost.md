# Product construction cost

Implemented and qualified at `605bd9c8e529a4e76ed4522fad72e8bc9a293c9e`,
from base `656352217125d84e3e4a827352f4b8d1a235afc1`.
Evidence: `/srv/swarm/evidence/inanna/product-construction-wave-20261103`.

## Implemented contracts

- Compiler projection keys and raw lowering share one lazy prepared-module input
  summary. Canonical prepared-body reuse carries the exact owner's raw projection
  alternatives. Every lookup retains full physical/context/generation checks;
  repeated inheritance does not duplicate alternatives. Canonical-task telemetry
  reports actual task provenance rather than inferring reuse from dependency changes.
- Native materialization maintains per-contribution receipts. Both closed-support
  merge consumers borrow exact selected incoming receipts and their reachable
  immutable blocks at close. One primary owner still determines the map delta.
  The resulting frontier prunes unused receipts/blocks without retaining its donor
  owner. Carried CIDs never authorize execution or broaden selected permissions.
- TPSTG/TPGRP/TPMOD decode through a bounded borrowed reader directly into typed
  products. Structural preflight and refusal precedence remain. Opaque group and
  interface bytes are preserved in canonical outer framing. Each product travels
  with its issued frame, deleting parallel sidecar joins and the redundant lookup
  map. Typed storage and scratch indexes are charged before allocation. Bounded
  rescans remain; this is not a single-byte-pass or exact RSS-accounting claim.

Supported behavior, wire formats, authority checks and resource limits are
unchanged. No global cache or new recovery authority was introduced.

## Qualification

The final production bundle compiled. All 19 joined native controls passed with
confirmed process/compiler cleanup; decoder qualification includes 83 focused
controls and the 1,004-program Haskell/GHC corpus. Raw projection inheritance,
the existing World history and frontend identity controls passed. Independent
source review accepted the joined revision. Removing donor forwarding fails its
cost oracle after cold-result equality passes; a separate wrong-subset mutation
is detected by the independent wire oracle.

Both alternating five-cell baseline/candidate pairs passed all typed outcomes
and stopped canonically. The workload covers publication, expected rejection
without publication, and subsequent reuse of prior bindings.

| History | Baseline | Candidate | Conditions |
|---|---:|---:|---|
| First five-cell history | 102.045 s | 96.462 s | Candidate overlaps qualification build |
| Second five-cell history | 102.980 s | 91.455 s | No concurrent root builds |
| Second pair's warm fifth call | 23.761 s | 16.597 s | Raw projection cache warm |

The second warm call's original-product demand allocated 7.84 GB versus 0.24 GB,
and took 5.29 s versus 0.23 s. Two distinct native materializations each imported
34 contributions with zero encoding; other materializations still encoded their
selected contributions. These are combined-bundle observations, not standalone
speedups attributable to the decoder. Compiler peak RSS did not consistently
improve: the second pair sampled 7.72 GB baseline versus 8.22 GB candidate.

A separate fresh Persona `runtimeSpec` run reached DeepSeek's own report after
36 completed provider rounds and 45 settled tool claims. Actual receipts establish
persistent notebook state, refusal recovery, file editing and stale-reference
refusal, Jev judgment, typed helper request/response/await, helper retirement and
memory inspection/update. Root quiescence and canonical host/compiler shutdown
were confirmed. The fixed benchmark uses Companion's memory-only spec; it is not
substituted for this Persona gate. Detailed artifacts are `final-alternating-comparison.json`,
`joined-donor-controls-results.json`, and `deepseek-final/root-report.md` beneath
the evidence directory.

## Residual costs and follow-up boundaries

Cold compiler construction, prepared-product recovery and worker rotation at the
unchanged RSS ceiling remain substantial. Lower warm-phase allocation does not
establish lower peak residency. No third timing pair is needed for the bounded
observed improvement; broader performance claims require broader measurements.
Baseline logs retain one old startup envelope field conflict; original resource
phase data remains available. Candidate timing envelopes parse completely.

Persona reported ergonomic issues around opaque note receipts, introspection
construction/discovery and effect/example documentation. Treat source-verified
findings separately from model misconceptions and the compiler tranche. Reload,
forms, Web, record actors and non-Text helper schemas were deliberately untested
in this exploration. No unexplained runtime failure or correctness regression was
observed; this qualification is not exhaustive correctness or portable-release
signoff.
