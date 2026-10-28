# Supplemental review and first joined checkpoint

Integration branch: `integration/g2-domain-runtime-20261023` in
`/srv/swarm/checkouts/tidepool-domain-runtime-join-20261023`.
Join base: `16c8a96e39c8f19ed99f8a404842003a92468d41`.
First fully tested source: `f3130b3b6dd1ff9f0efc7bbe4792b11c7b4b15aa`.
All seven parcels are joined through `f7842fb2ec`. S03/S07 combined execution
passed at `54b813627e91c96cd51d4a983165146c1828f1b3`, after the accepted
five-parcel checkpoint. Both received exact joined-source review without findings.
All seven worker parcels started from `590b3f3d6fd0ffce92ce58ad0aacb679faf2cf66`.

| Parcel | Accepted worker tip | Integration commit | State |
|---|---|---|---|
| S01 native test resource record | `8d6d33a84deb01d067fd326d07f37810c633c6ee` | `7c96b3bfae` | Joined; source and execution accepted |
| S02 command allocation key | `2c9288f0edbc75d3fdc37fd857fbea6206d94c63` | `dc5635d9dd` | Joined; source and execution accepted |
| S04 parsed status query/cursor | `ff94f853d14b34c2c281eaaed0ebf698351c1df3` | `f9a5d591a6` | Joined; source and execution accepted |
| S05 form payload selection | `545b0f30a9d295b680096550255f8477af13cd2e` | `9119e5ab3a` | Joined; source and execution accepted |
| S06 recovery attachment origin | `4673f2fba474f5e92be402864231459739f929e0` | `f3130b3b6d` | Joined; runtime and both host controls pass |
| S03 World binding facts | `85433b973f0d4a8aa5affa36d88c8220c58dd403` | `9fa1426721`, `8f0636391b` | Joined; source and execution accepted |
| S07 descriptor field view | `f5da71abe2e0b58b56f74f4e1b20ec295ea77e80` | `2984af9ba5`, `f7842fb2ec` | Joined; source and execution accepted |

Each parcel received a fresh Sol-high adversarial reviewer. S03's actual BaseWorld
linker test and S07's descriptor observer test were strengthened after review;
both now fail under a targeted mutation and pass restored. No product repair was
invented when review found only missing acceptance evidence. The five joined
parcels also received exact joined-source review, with no new finding.

## Four-question acceptance

1. **Who owns the decisions?** Native resource construction owns resource/scalar
   classification; CommandKey owns allocation coordinates; status ingress owns
   parsed query validity; each offered form entry owns identity and payload;
   recovery attachment owns Created/Existing origin. Existing execution,
   allocation, storage, lifecycle and codec owners remain authoritative.
2. **What disappeared?** S01's positional runtime-input return and resource-name
   whitelist; S02's tuple identity/indexing; S04's repeat parsers and boolean
   cursor conversion; S05's `optionIndex`, `!!`, and index-based payload recovery;
   S06's positional triple and `attached_existing_domain` boolean. S03 removes
   internal tuple indexing while preserving its exact edge codec,
   and S07's repeated logical-to-storage field/offset recovery in codegen.
3. **What independent evidence ran?** On the exact joined source: the full
   27-package generator check, 191 workflow tests, six node controls, 27 form
   tests, two runtime recovery controls, three actor status controls and two
   actual host recovery cases pass: 231 executed tests total. Host production
   and test consumers compile. Counts exclude compilation, listings and
   generated-property iterations. The second joined batch adds 15 passing tests:
   six World wire/history/selection cases, two heap, two representation and five
   codegen cases. `just fixtures-check usertypes-contract` independently verifies
   eight programs. Total: 246 tests across the two exact checkpoints, plus eight
   corpus programs; this is not 246 tests rerun at the second revision.
4. **What remains uncertain?** No full compiler/runtime matrices, frozen bundle,
   hosted reload/restart qualification, or performance claim follows from these
   mechanical parcels. All seven scoped parcels are accepted. Actor-terminal generator adaptation
   remains an explicit obligation when its separate repair joins S01.

Exact commands, source IDs, exit statuses and timings are retained in
[checks.json](/srv/swarm/evidence/inanna/g3-joined-supplemental-20261027/checks.json).
[Per-case reports](/srv/swarm/evidence/inanna/g3-joined-supplemental-20261027/case-evidence-index.json)
retain executable/resource hashes and output streams. Fresh and joined review
reports are under `/srv/swarm/evidence/inanna/g3-supplemental-20261027/s01` through
`s07` (`fresh-review-round1.md`, relevant round2 reports, and `joined-review.md`).
The second batch's [commands and exits](/srv/swarm/evidence/inanna/g3-joined-supplemental-next-20261027/checks.json)
and [15 retained case reports](/srv/swarm/evidence/inanna/g3-joined-supplemental-next-20261027/case-evidence-index.json)
record source `54b813627e`, artifact identities and hashed output streams.

The first host execution attempt failed during target analysis because this
checkout had not selected the pinned browser resources; it executed zero tests.
The coordinator ran `swarm-build bash scripts/buck2-configure.sh --tests --browser`
successfully and resumed only the failed/pending checks. The failed log is
retained separately. No product failure, passing skip, or cache cleanup is
inferred from that setup correction. Argon's unrelated dirty review file remains
untouched.

## Critical work remains separate

See [the current critical-path dispatch](critical-path-review-dispatch.md).
Inventory module eligibility, phase source observation, checkpoint late admission,
and actor custody handoff each have a named repair owner and fresh review.
Dedicated-session teardown remains a design review; capture/disposal has not
silently expanded into that larger lifetime migration.
