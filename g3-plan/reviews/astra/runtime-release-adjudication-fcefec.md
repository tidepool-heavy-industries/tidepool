# Runtime release adjudication at fcefec3b60

Review source: `fcefec3b600418e8c156d3ada02da31b1e3abdf0`; production source is
unchanged from `35079040ef`. This responds to
[Argon's release proposal](/home/inanna/.gemini/antigravity-cli/brain/9bc29193-195c-4f0d-9905-dc913b8a6eb4/argon_review_fcefec3b60.md)
and supersedes the release questions in the
[previous contract revision](runtime-contract-revision-350790.md).

Three Astra-high peers independently checked the proposal and owning source:
[disposal/enrollment](/srv/swarm/evidence/inanna/g3-runtime-phase-joined-20261028/plan-pair-review/argon-fcef-abandonment.md),
[scheduler/removal](/srv/swarm/evidence/inanna/g3-runtime-phase-joined-20261028/plan-pair-review/argon-fcef-scheduler.md),
and [shutdown/transfer](/srv/swarm/evidence/inanna/g3-runtime-phase-joined-20261028/plan-pair-review/argon-fcef-shutdown.md).
The coordinator directly checked the decisive source paths. This is source and
design review, not new execution evidence.
The [next bounded adjudication](runtime-bounded-adjudication-4f17.md) records
Argon's revised tables, accepted directions and the isolated registry repair.

## Release disposition

No blanket release of Tasks 2.1/2.2/2.3/3.2 follows from this proposal. Existing
bounded implementation permissions and joined Task 2.1 work remain unchanged.
Task 3.2 may develop histories against genuine current owners; it cannot claim
acceptance of the unimplemented lifecycle. Ordinary abandonment, the shared
scheduler, lost-behavior claim migration and dedicated removal remain held.

C1 finite compiler work is now joined and independently accepted at `bdc05191fc`:
11 joined cases pass and five affected targets compile. The
[receipt](/srv/swarm/evidence/inanna/g3-runtime-phase-joined-20261028/host-operation-residency/joined-bdc05191/acceptance.json)
separates those checks from renderer, abandonment, scheduler and removal work.
These results do not close the design gates below.

## Agreed distinctions

- Execution staging and independently transferred callback custody have different
  lifetimes. Whole-scope retirement cannot substitute for a reviewed staging
  cleanup, and HOST acceptance is not public publication.
- The affine task-loss trigger belongs on OwnedExecution before private issuance.
  Enroll the private obligation inside the existing registered compiler operation.
- Exact entry/epoch coordination, retained capability claims and coalesced wakes
  are appropriate requirements. Unknown without custody is not retention.
- Normal and abnormal shutdown must share actual owning operations and exclusive
  claims, with retained payload across cancellation. They do not need a second
  inventory or a new twelve-claim framework merely to mirror a table.

## Q1/Q2 — Disposal and publication remain separate authorities

At `admission.rs:159–205`, PrivateExecutionAdmission has a direct lexical lease,
Open/Freezing/Frozen/Superseded phase state, and
`final_intent: OnceLock<Arc<FrozenWorldExecution>>`. Proposed Published/Abandoned
variants require an explicit migration; `PrivateFinalIntent::Publish` is not an
existing gate. `publish_private_execution` freezes before checking cancellation
(`resident_workbench.rs:13379–13410`), so refusing all frozen intents strands a
valid frozen-but-unpublished cancellation. The frozen intent itself retains
`_private_scope_lease` (`paired_publication.rs:822–859`).

The next disposal design must bind the original PublicationDecision and separate
freeze, claim, actual commit/refusal/uncertainty and private retirement. Successful
publication alone cannot consume unfinished cleanup. Borrow the capability from
its retained claim across fallible work; by-value consumption with an Err return
does not recover it on unwind. Preserve exact recorded owner/scope/epoch
authentication rather than replacing it with `issued_epoch <= current_epoch`.

`RuntimeLexicalScopeLease::retain_unconfirmed_source_custody`
(`admission.rs:2372–2387`) stores the same Arc in uncertain targets. Therefore
Weak upgrade cannot issue DeferredToRetainedCallbacks: it does not identify the
holder, prove a callback transfer, or establish compiler settlement. Specify all
execution-owned holds and the real recipient/receipt of any surviving custody.

Queued private HOST debt must be reconciled by exact write identity. The current
`settle_retired_scope` requires a dead scope; `unapplied_visible_hosts` omits
already-applied accepted progress. A new staging operation must preserve leased
binding/native/source dependencies and source uncertainty. Do not invoke the
public binding retirement entrypoint recursively while holding queue/state locks.
The existing literal callback fixture cannot prove HOST dependency preservation;
add a real published callback capturing hidden and accepted visible HOST inputs,
followed by suffix failure, disposal, collection and registry expansion.

`InvocationWork::close` is synchronous cancellation/fencing; `cleanup` retains
compiler settlement observations (`invocation_work.rs:1197,1258`). The new terminal
owner must await or observe actual settlement before confirming enrollment
cleanup. The eleven-step transfer table is a useful set of cuts, not a proof
that close waits for late enrollment.
Preserve existing detached notification delivery and retained request notices.

## Q3 — Complete the scheduler and surviving debt owner

The nine-row table omits BlockedOnHolder + request_drain. Busy observation and
parking must also be atomic with, or rechecked against, actual check-in; a holder
can return between them. Distinguish checkout contention, live-resource debt and
terminal uncertainty, and name each unblock event without a no-progress loop.
There is no CheckInGuard or Retiring slot at this source.

The proposed retained locations are migrations, not existing facts:
WorkbenchExecutions is an invocation/replay journal (`workbench_ledger.rs:421`);
RetainedActorExit holds terminal/cleanup evidence and compiler registrations
(`termination.rs:1394–1417`); PendingChildTeardown is on ResidentMachineAccess.
AgentForget removes actor records (`resident_actor.rs:7274`). Any new retained
capability owner needs a refusal/transfer rule at forgetting and entry replacement.

`SessionRegistry::settle_retire` (`registry.rs:840–856`) receives only the receipt
and reason; it removes/tombstones the entry and wakes waiters. A Running slot has
no machine. Registry retirement is not a scope/native cleanup receipt. Keep actual
machine cleanup and unconfirmed debt under an owner that survives its removal.

Final-zero removal still needs exact release-before-count ordering, uncertainty
accounting, a post-zero drain and the no-new-issuer proof. Retained source aliases
can enqueue uncertainty under source_issuance without checking out the registry.
Prove coverage by finite work or a synchronized cutoff. Do not add a Retiring
state unless the existing checkout is insufficient; a new state needs restoration,
blocked-debt and waiter-epoch semantics too.

## Q4 — Use the real shutdown payloads and transfer cuts

The proposed twelve rows omit or mislocate real fields. In particular,
RetainedHandler carries standing, committed state, sources and shutdown-hook roots
with placement (`replacement.rs:52–58`), not only an ActorPlacement. Split release
of those roots from retention of the still-owed placement receipt. Workspace
transfer, replacement channel send and later request/command transfer have distinct
commit points; failed send restores custody (`replacement.rs:267–278`).

The claimed acyclic graph omits
`WorkspaceCustodyOwner -> RetainedActorExit` (`resident_actor.rs:3144–3167`).
Retaining that workspace owner from claims on the same exit creates a cycle.
Choose one concrete owner and trace nested payload/closure edges. Terminal
publication must precede workspace terminal projection (`resident_actor.rs:3225`);
cleanup confirmation and host delivery remain separate. An uncertain authored
hook must not run again, but its cleanup debt cannot be discarded as Settled.

Normal shutdown and the already-installed abnormal callback need shared claim
arbitration. LocalActorState can run abnormal retirement before the serial worker
finishes; a rejected completion's second callback must not independently retire
the same resources. Preserve actual AcceptedRequestSettlement publication states,
prepared-successor ownership and existing detached notification delivery.

## Next review inputs

Update the owning task contracts, then review three small source-backed artifacts:

1. **Disposal:** one real issuer/claim/borrowed retirement interface and a table
   for frozen cancellation, uncertain commit, stale-epoch queued debt, active work
   and callback-backed dependencies. Identify every lexical/native hold and its
   final recipient. Include refusal and unwind preservation.
2. **Scheduling:** the complete wake/driver transition table bound to actual
   checkout methods, plus the capability owner surviving AgentForget and entry
   replacement. Show Busy/check-in and blocked/drop cuts, and forbid interpreting
   registry removal as physical cleanup.
3. **Shutdown:** one rejected-completion/retained-predecessor slice using actual
   payloads and existing abnormal ownership. Show cancellation after roots are
   released but before placement receipt, both callback orders, failed/successful
   successor handoffs, and terminal-before-workspace projection without a cycle.

These are design and discriminating-test handoffs, not permission to create the
proposed shared machinery yet. Each can become an implementation parcel after
its first actual consumer and refusal/unwind contract pass independent review.
The owning [2.2](../../epic-2-private-execution-lifecycle/task-2.2-actor-execution-authority/TASK.md),
[2.3.1](../../epic-2-private-execution-lifecycle/task-2.3-autonomous-drop-cleanup/subtask-2.3.1-guard-and-registrations/SUBTASK.md),
[2.3.2](../../epic-2-private-execution-lifecycle/task-2.3-autonomous-drop-cleanup/subtask-2.3.2-cleanup-drain/SUBTASK.md)
and [3.2](../../epic-3-verification-and-qualification/task-3.2-fast-runtime-actor-matrix/TASK.md)
carry these gates and acceptance histories.
