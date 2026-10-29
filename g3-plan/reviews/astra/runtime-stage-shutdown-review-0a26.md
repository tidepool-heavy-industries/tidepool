# Issued settlement and retained run custody: review of 0a26

Reviewed the corrected [Argon specification](/home/inanna/.gemini/antigravity-cli/brain/9bc29193-195c-4f0d-9905-dc913b8a6eb4/argon_review_0a26ab1ee4.md)
against plan `0a26ab1ee4` and joined source `405428318c`.
The [stage](/srv/swarm/evidence/inanna/g3-runtime-phase-joined-20261028/plan-pair-review/argon-0a26-stage.md),
[shutdown](/srv/swarm/evidence/inanna/g3-runtime-phase-joined-20261028/plan-pair-review/argon-0a26-shutdown.md),
and [placement/registry](/srv/swarm/evidence/inanna/g3-runtime-phase-joined-20261028/plan-pair-review/argon-0a26-placement.md)
peers checked actual issuers and consumers. The coordinator directly read compiler
admission, machine/cleanup access, declaration reservation/adoption, operation
receipts, canonical source records, realm reconciliation and the host error handoff.
Source findings and proposed contracts below do not establish execution acceptance.

## Accepted corrections and remaining stage gate

The corrected specification distinguishes the private lexical original from the
published World's original, uses actual weak canonical records, keeps claimed
writes outside admission, and labels new APIs as proposals. Keep those changes.
Prerequisite validation must follow each node's actual owner and recorded epoch
under the canonical graph's lock discipline; do not impose the cleanup caller's
owner/epoch on unrelated prerequisite issuers. Preserve the existing semantic
fallback in retained_world_key_is_current, which permits independently revalidated
binding selections when the full key changed.

Use a narrow terminal operation for the exact already-issued reservation, coupled
to its stage cleanup claim. CompilerWorkAdmission has only Active and Publication;
this consumer needs no generic cleanup compiler mode. Absence of an ambient source
transaction is not an authority proof. The normal wrapper requests its compiler
ticket inside with_machine, after context installation; that installation can
refuse first. Existing stamped cleanup also checks the current epoch. Recorded-owner
cleanup therefore needs an explicit owning entrypoint, not a silently weakened
ordinary wrapper. Preserve the existing prefix/checked-work failure fallbacks and
retain the claim if cleanup checkout fails. The Arc reservation is not an affine
once-only claim; do not describe every refusal as stranding Active.

The proposed actor result still loses evidence. WorkbenchOperationDisposition has
no Cancelled variant. settle_prepared_operations only revises Prepared entries;
the current unit's committed/unknown/read/staged operations must also be moved into
an actual terminal item receipt. Returning only cursor.receipts lets workbench_response
fill that position with an empty NotRun receipt. Preserve current-unit output and
recovered bindings as the existing workbench_failure_from_active_unit does.
Do not turn every cleanup failure into RequestCancelled: retain the actual failure
or cancellation cause while preventing Committed, after_tool and trailing work.
The owning Task 2.2/2.3.1 consumer remains held on this complete transition.

## Retained packet: use a real receiving lifetime

Accept close/drain at teardown, armed custody through fallible activation, and
pending successor abort without successful replacement evidence. A normalized
packet must still account for nested staged startup owners and live successor
references; open WorkspaceCustody trait objects are not a proof of a strict DAG.

Final inbox Drop cannot solve survival by moving debt into a registry whose last
Arc is about to drop. Nor does ForestRootShutdown::RunResources carry exact custody:
its cleanup result is an observation. Forest shutdown has early returns, timed-out
roots and late producers. Releasing source/startup fields before accepting the
remaining obligation is not an established last-owner handoff.

There is a concrete smaller receiving boundary to investigate. The host already
returns RetainedInteractiveFleet through handoff_application_owners as an owning
error; HostCommandError::Other retains that error through process reporting.
Forest shutdown currently formats its unconfirmed observations into strings.
A typed run-custody handle could retain the same inbox through that existing
return path, including when the applications task has finished. Acquire the handle
before the shutdown await, preserve late producer intake and failed-startup paths,
and inspect spawn_resident_root_in_incarnation, which drops a temporary forest
while returning actor/task handles. This is a concrete host-lifetime proposal,
not an already implemented receiver or a promise of settlement after process exit.
Keep the packet held until its actual constructor/consumer transfers are reviewed.

## Released narrow realm reconciliation repair

ResidentSession::close_realm first closes native frames, then calls the public
Retired observer inside Vec::retain over parked metadata. A first callback panic
can leave current/unvisited dead metadata after native frames are gone. Release
the bounded repair through this existing consumer: partition all metadata against
actual surviving frame IDs before external effects, then process retired entries
in their existing order, notifying before dropping each entry's metadata.

The local owner retains unprocessed entries across panic. Successful return retains
the existing counts; a panic does not fabricate a receipt. Test two removed frames,
a surviving sibling and first-observer panic using non-mutating inspection, plus
normal event/drop order and actual owning realm controls. No new public placement
API, durable debt store, scheduler or final-removal rule belongs in this parcel.
Full placement still needs to distinguish cleanup-owned roots from external holders,
preserve original-only uncertainty and identify the wake/progress owner. Deferring
on every live handle forever is not a complete disposal design.

## Implementation and next peer work

Actor registry consolidation remains released and under independent review. Its
real cross-wrapper, HOST and parked callback controls pass; matched old-map controls
fail their intended gates. Remaining consumer/default checks are still running.
Remove the unnecessary whole access-wrapper capture in with_host_machine using the
actual actor registry Arc; preserve F1 settlement and lock ordering.

HOST custody is independently accepted on its joined checkpoint; common source
action is independently accepted at `405428318c` with four bounded joined passes.
The [checkpoint](../../wave-1-checkpoint.md) retains exact evidence and limits.

For Argon: review one concrete issued-discard operation plus its real terminal
receipt, and one typed host-return custody path including cancellation/late intake.
The narrow realm repair and registry consolidation can proceed while those two
interfaces are resolved. Avoid expanding either into the held removal protocol.
