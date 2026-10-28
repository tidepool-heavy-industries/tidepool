# Critical-path review dispatch to Argon

Inspect these immutable commits, not the workers' moving working trees. All
objects are available from the integration repository. Reviews are source
adjudication requests; passing component counts do not accept the complete wave.

## 1. Checkpoint registration versus issuer retirement — first priority

- Checkout: `/srv/swarm/checkouts/tidepool-g3-w2-child-transport-20261027`.
- Base: `c9589cffe3fc0c94f49e79174410a79ed0bb2f65`.
- Candidate: `575c0820bf4e5e829f6601477bc3f6921d4a32c3`.
- Proposed repair: `b13abe8647e2e0f483310b305fe693a6c2312a74`
  (compare against `575c0820bf`; compilation/execution and fresh review are pending).
- [Fresh review](/srv/swarm/evidence/inanna/g3-foundations-20261027/cleanup/checkpoint-fresh-review-round1.md).

Source finding: cancelled blocking capture can register Pending after issuer
shutdown's sweep, leaving the new inert affine A disposal without a cleanup
request. Current runtime 2/2 and actor 18/18 controls pass; the cancellation
control covers insertion before the sweep, not this reverse order.

Review the atomic boundary between registry insertion and exact-issuer cutoff.
The author is repairing it in the existing registry: a late admission retains a
Failed disposal obligation and returns its typed cleanup request to the still
owning capture checkout. Verify refusal/unwind retains retry authority and that
no raw scope, observer, weak count, or timeout substitutes for a disposal receipt.
This is independent of the machine-teardown extension below.

## 2. Dedicated-session teardown — design, no implementation commit

- Integration reference: `f3130b3b6dd1ff9f0efc7bbe4792b11c7b4b15aa`.
- [Proposal](/srv/swarm/evidence/inanna/g3-foundations-20261027/checkpoint-teardown-continuation-design.md).
- [Fresh critique](/srv/swarm/evidence/inanna/g3-foundations-20261027/checkpoint-teardown-design-fresh-review.md).
- [Coordinator questions](checkpoint-teardown-review-questions.md).

Before accepting residency transport and removing `session_retained`, resolve:
distinct-session replacement's retained predecessor has no automatic teardown
registration; `stopped` can await notification delivery before registering;
and counted custody can reach zero before later fields enqueue native release.
Trace RootCustody, CustodyTransfer, and PreparedSourceStartupEntry destruction.
Compare existing terminal observation and custody owners with the proposed pin;
do not introduce a mirrored actor/session count. Abnormal loss must also have
an owner that requests teardown when `stopped` never runs.

## 3. Prior-native module eligibility — parallel compiler review

- Checkout: `/srv/swarm/checkouts/tidepool-g3-foundation-inventory-20261027`.
- Cumulative base: `1e05613f4f0a81ddf7cd178f921e54299052f241`.
- Candidate: `ef9bf53080806d45142289e1e8c20f15e2a90499`.
- Proposed module-gate repair: `bca506927f59a6b612f900be9b56f94c70ad7805`
  (seven focused cases pass; fresh review and integration pending).
- [Existing independent review](/srv/swarm/evidence/inanna/g3-foundations-20261027/inventory/independent-review-ef9bf530.md).

Seven cases pass, but coordinator review found that prior native binder backing
enters inputBasisBindings without its issued module ownership entering the
HOME-recovery gate. Existing certification forbids re-emitting an already native
module; the worklist should enforce that owner boundary before lowering, even
for an empty filtered view. The author is preparing a bounded follow-up using
actual targetNativeOwners in CertifiedStageNativeStore, preserving source-only
canonical recovery when no prior native module owner exists. Review the full,
empty, warm-cache refusal and genuine source-only recovery contrast. Do not
derive native ownership from source-capture presence or Name census alone.

## 4. World provenance/phase installation — secondary compiler review

- Checkout: `/srv/swarm/checkouts/tidepool-g3-w1-bash-20261026`.
- Focused base: `d5a116704a31ad38ea2e8f4cce2ab48d0a071c4e`.
- Candidate: `0ee89f0ff984c0113509fad4422e7c636d957c25`.
- Follow-up: `24c8b62f7e243fbabc24c5bbab67e637283eaf03` repairs the fixture
  and completed-basis result handoff; review this revision for the remaining
  source-observation mismatch.

The completed-basis/WorldLexicalInputs slice compiles. Matrix02's new fixture
assumed a Core-to-Acceptor canonical edge that the genuine certificate lacks;
this is a fixture finding, not evidence to weaken product authority. The author
is using the real Core-to-Duration edge and removing unrelated recipe roots from
the paired fresh-import histories. Review physical/source-less receipt separation,
the completed owner through every consumer, and the genuine negative/positive
reachability premise. Matrix03 at `24c8b62f7e` now reaches the first mixed disk
control and refuses `Tidepool.Aeson`: the completed qualified physical graph has
additional modules absent from the raw-only source observation used by final
installation. The owner must issue one coherent completed physical observation
without broadening lexical authority. Final after-load consolidation remains
outside this slice. Repeated resident invocation alone does not establish
committed source-cache reuse.

## 5. Actor workspace custody — optional adjacent lifecycle review

- Checkout: `/srv/swarm/checkouts/tidepool-g3-actor-terminal-20261027`.
- Focused base: `9e957f745ea2005ebbf9b5947c7f62ad3fb84d52`.
- Held candidate: `10cc33c8073976f66c7d1dec148cea275cb12eff`.
- Proposed owner-handoff repair: `e068f5766c388242fddd9fb47ef61fe265405661`
  (source review underway; test-fixture corrections and final execution pending).
- [Round 2 findings](/srv/swarm/evidence/inanna/g3-foundations-20261027/actor-terminal/fresh-review-round2.md).

The single workspace owner still loses terminal observation when installation
finishes after the empty-owner callback, or replacement sends custody before
successor activation. Author and fresh reviewer are repairing these windows.
Check the revised owner against the existing retained terminal authority;
another independently maintained terminal cache would recreate the original
problem. The separate host Retired delivery limitation is not claimed fixed.
