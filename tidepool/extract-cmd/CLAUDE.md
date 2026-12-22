# tidepool-extract-cmd — compiler-worker boundary

## Charter

This crate is the public process boundary for extraction. It owns:

- the human-facing CLI;
- strict extractor binary resolution;
- typed request construction and encoding;
- direct and resident-worker transport;
- process lifecycle and invocation accounting.

The Haskell executable behind this crate is a compiler worker. It receives a
versioned domain request, runs GHC, and returns compiler artifacts or
diagnostics. Do not put command-line grammar, JSON control planes, daemon
policy, or caller workflow orchestration in the worker.

Artifact decoding belongs to callers. Content-addressed compilation caching
and toolchain validation belong to `tidepool-toolchain`.

## Execution contract

`ExtractCmd::bind()` resolves one opaque compiler endpoint before callers use
its identity. A daemon is preflighted and epoch-bound; an unavailable daemon
before submission binds direct. `CompilerEndpoint` owns library execution;
requests with input descriptors and owned lookup directories move one
`CompilerInputResources` through `execute_with_input_resources`, while plain
requests use `execute`. An epoch/stamp rejection is known unsubmitted and may
be rebound and re-keyed; after acceptance, a lost response is indeterminate
and is never replayed.

Ordinary daemon mode exits when its request or RSS rotation bound is reached.
`--persistent` keeps the daemon endpoint alive and rotates only the pinned GHC
worker, for a long-lived owner such as one Exomonad tmux session.
Scoped daemon binding retains its preflighted socket, boot epoch and producer
without reserving a worker or CPU grant. The first execution admits the exact
captured endpoint; stale epochs refuse rather than silently rebinding an already
prepared offer. Direct identity handshakes retain their existing child owner.
An explicit compiler transaction pins that worker across its ordered requests;
rotation and request-local compiler cleanup occur when the transaction closes.
The private source-free exact-input exchange requires that pinned transaction.
Its complete acquisition uses the existing exact-scope manifest and descriptor
owners. Typed control results travel on the machine channel; captured stdout
remains diagnostic text. Malformed accepted control responses poison the same
transaction and retain END/input ownership without replay. Framing alone does
not authenticate a root or issue a reusable realization.
World preparation uses `execute_with_native_demand` in that same explicit
transaction. The request's held semantic owner supplies `NativeDemandResolver`;
the daemon only relays its bounded `NativeDemand`/`NativeReply` exchange. A fresh
request nonce, full admission/World/input identities, actual stage and monotonic
request sequence correlate replies; they confer no authority. Semantic refusal
is distinct from transport failure and permits one failed terminal response.
The same absolute same-host `CLOCK_MONOTONIC` deadline covers worker IO, relay
IO and cooperative host resolution. Existing host checkpoints inherit that
deadline and cancellation observer without borrowing the mutable transaction.
Intermediate frames share the response payload budget and never count as
terminal outputs. A one-shot EOF endpoint refuses exchange-dependent work.
Readiness checks require an unbuffered sole reader: buffered bytes may already
exist when the kernel descriptor reports no readiness. Retirement unblocks the
exact client read half before joining relay IO and retains the write half for
worker retirement evidence.
An ordinary one-shot response is delivered only after the worker acknowledges
transaction cleanup, so a client closing after receiving it preserves the warm
worker. Explicit transactions stream request responses and acknowledge cleanup
separately when the client closes the transaction.
Daemon writes use one absolute deadline per response event, including headers,
payloads and failure reports. The shorter of the request timeout and the
five-second close window applies. Native exchanges keep any earlier deadline.
If delivery fails after writing part of an event, the connection closes
without appending retirement bytes inside the incomplete frame. The worker
owner still settles the transaction. A client that stops reading cannot pin
process replacement or daemon shutdown indefinitely.
Request-owned input descriptors and owned lookup directories stay alive through
that acknowledgement. Scoped callers register the original physical owner with
the transaction owner; uncertain
settlement carries physical custody in the retained close evidence. A request
response, cancelled waiter or missing scope does not establish input release.
Standalone input-owning invocations consume the exact bound endpoint into an
explicit transaction. Their caller supplies an affine close sink whose recipient
survives operation unwind; normal return preserves the action and independent
close. Publication consumes an opaque `CompilerTransactionSettled` issued by
that outer owner; reporting outcomes and cloned close observations carry no
publication authority. Prepared runtime products retain their exact scope
origin and publication refuses a settled product from another scope, including
a fresh transaction that never started native work. Nested observations are aggregated before issuance and
cannot clear earlier uncertainty. Joining an existing scope keeps final settlement with its outer owner,
and does not invoke the supplied local sink. `SpawnError::submission_status`
distinguishes a rebindable refusal from capacity and cancellation before
submission. An explicit BUSY after cancellation proves that this attempt
never started. EOF during admission retains uncertainty. Preserve that
distinction when deciding input custody, even if cancellation was requested
locally. An uncertain close never authorizes replay.
Every request against the pinned worker (plain and transaction-pinned alike),
and each worker transaction begin/close acknowledgement, is bounded independently
by the configured request deadline (`--request-deadline-secs`,
default 15 minutes); a worker that never replies is killed at expiry and the
daemon recovers it through the same worker-replacement path a crash uses,
which only `--persistent` survives.

Host-side preparation polls `compiler_host_checkpoint` within the same compiler
scope. It returns `io::ErrorKind::Interrupted` when that scope is cancelled;
unscoped work is allowed. Polling acquires no endpoint or admission and leaves
accepted-request and END cleanup custody with the original owner.
Post-close admission receives `HostAdmissionCancellation` explicitly from the
invocation's compiler cancellation owner, carried by its settled product. This
logical stop edge retains no transport and survives END and thread-local scope removal.
Post-close sealing enters that explicit observer's synchronous `run_sync`
extent so existing deep host checkpoints retain the stop relationship. Nested
host observers all apply, and unwind restores the previous extent. This scope
does not install, close or borrow a compiler transaction, and never spans await
or propagates to a new thread implicitly.
Path-based request inputs retain their directory owner through END with
`retain_compiler_input_directory`; unconfirmed closure keeps that owner in the
existing close evidence.

Direct identity and transaction-BEGIN handshakes share the same process owner.
A scoped cancellation token arms the child immediately after spawn, before
identity reads; explicitly bound transactions arm it before BEGIN. Each
handshake has a five-minute absolute deadline and readiness-polled reads, so
partial replies do not renew the bound. Identity refusal remains known
unsubmitted; BEGIN ambiguity remains indeterminate. Refusal, cancellation and
timeout settle through the endpoint's existing child termination/reap owner.

A persistent daemon runs pinned GHC processes. Each has one boot identity,
one memory footprint and a private ordered stream per transaction lane.
`--lanes N` selects the number of lanes per process. When omitted, the
single-process resident owner (`--owned-daemon-serve`) selects up to four
lanes within the observed CPU capacity. Explicit multi-process pools,
finite qualification and raw daemon commands default to one lane per
process. Admission checks explicit widths before preparing the worker,
binding a socket or acquiring package source.
A multi-lane worker receives inherited Unix socket pairs in
`TIDEPOOL_WORKER_FDS`, ordered by zero-based lane index. The v5 worker loop
uses stdin and stdout for process control and a fixed RTS capability budget.
The same budget bounds all concurrent grants in that process, in addition
to the live host limit. A draining process keeps its memory charge and
stops receiving grants until its replacement boots. The direct and
single-lane worker loops use v3.

A shared BEGIN sends tag 2 and the exact nonzero admission ID as a
little-endian u64. The daemon issues this ID once. A socket can be retired
before GHC observes its BEGIN, so lane counters cannot establish identity.
Serial BEGIN still sends tag 1 and serial diagnostics use the transaction
ordinal within that process.

A v5 worker confirms its installed lanes and actual RTS capability count
on its private control pipe. After any package boot proof it writes
`TPLANE05` followed by those two little-endian u32 values. Initial and
replacement launches require this frame from the matched worker. Both boot
checks share one deadline per launch. The daemon announces readiness only
after all workers have started and the package association has succeeded.
A failed boot follows the existing process retirement and scratch cleanup path.

One accept owner checks epoch and deployment, then issues grants and
admission IDs. Preparation preserves one foreground lane and its CPU budget
as processes drain. An eligible idle lane on the hinted process wins, then
any eligible idle lane.

Serial and shared pools retain up to 64 decoded foreground
transaction headers in arrival order. Each waits with just its socket and
affinity hint. A release or worker transition wakes the accept owner, which
rechecks deployment and capacity before assigning a grant. A host CPU limit
can change independently and gets a bounded recheck. Peer cancellation,
PREFLIGHT and STOP remain observable during the wait. STOP or withdrawal
rejects unaccepted waiters before draining accepted work. Overflow, one-shot
requests and preparation use bounded BUSY retries. Only an idle lane can
accept a transaction. Waiting owns neither a worker reservation nor a CPU grant.

Closing consumes the transaction. Only a ready stream can send END. A
timeout before the next event leaves framing intact for draining retirement
evidence. After a partial frame the client can only disconnect. A disconnect
by itself never establishes that the daemon released the worker.

A location denotes a process incarnation, and `worker_lane` identifies the
ordered stream within it. Active and already accepted transactions never
reroute. An issued CPU grant survives transaction cleanup and any owned
process rotation. `compiler_capacity_release` records the exact admission
after release, including failed delivery and cancellation. STOP and deployment
changes drain accepted work before closing the listener backlog.

Once a shared lane enters END, client cancellation gives the worker a
bounded chance to finish cleanup. The worker's acknowledgement proves
release. The cancelled caller still cannot publish. If the worker stalls,
the daemon interrupts and retires the lane within the close budget.

On loss of a shared transaction the daemon queues a
fresh connection on the inherited private listener `TIDEPOOL_WORKER_REARM_FD`
and sends the lane index as a big-endian u32 on stdin. The worker echoes it
on stdout after joining that lane and rearming it. Only then does the daemon
shut down its end of the old socket. This receipt retires the resources
of that transaction only. Cancellations serialize on the control pipe.
Other lanes can place and execute requests while cleanup runs. Loss of
the receipt or a hard process fault requires process retirement and
interrupts every unfinished lane in that process. A broken write can race
a valid incoming retirement. The close owner may still drain it from a
known event boundary and must check the actual BEGIN slot if observed.
Accepted requests are never replayed.

While waiting for a client command, its body or a native reply, the
daemon waits on the worker's output descriptor alongside the client.
The worker owes no frame at those boundaries. Output or closure fails
the transaction even if the client stays quiet. END has a separate
acknowledgement reader.

Before each BEGIN the slot checks for process exit, including when other
lanes still have clients. An admission stays with its lane across replacement
because no transaction has started. Check for client cancellation after
waiting for the process or its replacement, before giving the worker BEGIN.
Reap a failed or aborted process and remove its scratch before replacement.
Only an orderly shutdown with successful exit can preserve warm scratch.
Final STOP reports unsuccessful worker exit.

Each process withdraws all its lanes together on confirmed permanent loss.
Healthy processes keep serving. A draining process still counts as live
until replacement fails. The final loss retires the endpoint without
waiting for another request. Only the accept owner holds lane senders.
Closing a group lets idle lanes exit and accepted grants settle before
their supervisor joins. A queue disconnect before acceptance refuses only
the pending grant. Unconfirmed retirement of a shared process or its
successor stops the endpoint and retains the actual owner and grants.
Otherwise quarantined grants could block healthy lanes indefinitely.

Daemon acceptance issues an admission identity before the queued worker starts.
An accepted job and its client socket transfer together after the whole ACK
is written. Until BEGIN, dropping that job sends a failure naming the exact
epoch and admission. This releases only that request's inputs. The close is
abnormal and cannot authorize publication or replay. No worker location,
termination or reap is implied. Once BEGIN may have started, only the worker
owner can settle the transaction.
Only a successful worker BEGIN issues the actual daemon epoch, slot and existing
worker boot nonce. The v9 transaction stream carries that location once before
output or END acknowledgement; malformed, duplicate, late or wrong-epoch metadata
poisons accepted framing without replay. Failure before BEGIN leaves location
unobserved. Returned daemon transaction results carry this actual location;
direct and ordinary one-shot results make no cross-process residency promise.
END acknowledgement does not establish idle capacity: the existing resource
permit remains held through owned worker rotation and records its release.
Replacement startup takes the complete slot namespace before boot IO can
refuse. An uncertain replacement retains that namespace and its actual enclosing
acceptance grants together. Disposing the failure retries exact child retirement;
if reap remains unconfirmed, the unresolved owner and grants stay retained for
process lifetime rather than authorizing capacity reuse.
Confirmed retirement after boot refusal still preserves the primary error,
independent checked scratch failures and the exact no-live-child cleanup owner.

Requests and transaction acquisition declare `CompileWorkload::Foreground` or
`Preparation`. Existing calls default to foreground. Required root installation
is foreground; optional proactive preparation declares preparation before BEGIN.
The versioned worker envelope carries positive jobs and runtime capabilities; the
daemon replaces caller values with its admitted grant. Grants stay fixed across
an accepted transaction. Nested default transaction helpers join an explicit
outer transaction and retain its workload. Workload is urgency, not artifact
identity. Explicit classification belongs inside the actual blocking compiler
closure rather than depending on implicit propagation across async tasks.

The `--workers` setting controls the number of resident GHC worker processes;
foreground job width controls module scheduling and the worker executor within
each process. They are separate limits. Defaults allow two foreground jobs and
four preparation jobs per request, bounded by aggregate effective CPU
availability. `--foreground-jobs` and `--preparation-jobs` select positive
maxima for the qualification matrix. The Exomonad `[compiler]` configuration
can set `foreground_jobs`; omission preserves the daemon's default of two.
Changing job width does not add worker processes, but can increase one worker's
RSS and make its existing rotation ceiling arrive sooner. The accept owner
observes ancestor cgroup quotas/cpusets, ancestor memory remaining and host
memory headroom before acceptance. Preparation cannot borrow the reserved
foreground CPU allowance or reserved lane. These defaults require measured latency
qualification; available CPU count alone does not establish a passing allocation.
Explicit `max` and a controller file absent from an existing cgroup impose no
additional memory limit. Unreadable or malformed installed memory limits, missing cgroup
directories, and unusable usage evidence under a finite limit establish zero
headroom; they cannot substitute host availability for the enclosing constraint.

A daemon with one live lane or insufficient CPU for a separate foreground
reservation reports a typed preparation-capacity refusal immediately. This proves
non-submission and permits neither a busy retry nor direct rebinding. Foreground
continues to use the serial worker. Memory-footprint refusal also remains
known unsubmitted without escaping admission through a direct worker.

Worker count still derives from the smaller of the historical 21 GiB pool budget
and current memory remaining after host/cgroup headroom. Explicit `--workers`
selects count; `--rss-ceiling-mb` remains a settled-request rotation threshold,
not live admission. Startup rejects a pool whose measured warm-worker footprint
cannot fit its actual budget, before spawning workers or publishing a socket.
Each process owns one memory charge across its lanes. Live admission sums
each process's remaining growth to the warm footprint against current
headroom. For the pool budget it charges at least that footprint per process
and retains any excess RSS until confirmed retirement. Unconfirmed workers
keep their charge. Excess waiting for a drain causes temporary backpressure.

The process owner checks the settled footprint even on lane cancellation.
If a sibling is running, an oversized sample pauses new grants until a final
quiescent observation. Excess above the ceiling or pool budget at that point,
or missing RSS evidence, causes rotation. Logs retain sizing and each admitted
slot, workload, jobs and capabilities.

Mutable GHC interface/object products are private to a daemon epoch and worker
lane below the requested logical build-products root. Successive requests and
worker rotations reuse that slot's directory only after its former child is
reaped. Independent daemons and direct invocations receive fresh namespaces;
disk warmth across daemon reboots/direct invocations is deliberately sacrificed
for exclusive output ownership. This transport placement preserves logical
request identity for diagnostics and native product admission. The native
module-candidate store remains independently owned. The process owner removes its private scratch
directories after its final child is reaped, preserving the logical root and
other owners. Ungraceful frontend/daemon death can leave orphan directories;
this boundary does not sweep another process's outputs.

Idle worker slots wait for accepted requests. The daemon starts resident workers
with `+RTS -I0 -RTS`: idle major collections cannot hold the retained heap when
another request arrives. Ordinary allocation-driven collections remain enabled,
as do live memory admission, settled RSS rotation and process deadlines. Finite
direct workers retain the RTS defaults. RTS startup configuration belongs to the
trusted process owner and environment; compiler request payloads do not contain
RTS arguments. Disabling idle collections also defers idle finalizers and GHC's
idle deadlock detection; the daemon's bounded operation and process owner remain
the liveness authority for blocked resident requests.
Source compilation can run compile-time IO, so daemon startup and idleness never
replay a caller's request.

The spawn counter counts logical extractor invocations, including requests
served by a resident worker. It is an observability API, not a process-fork
counter.

The native owned-daemon runner publishes the PID, producer and epoch from its
preflighted daemon to both the child measurement environment and lifecycle
report. It refuses inherited compiler ownership coordinates. Test this handoff
through the actual frontend as well as its projections; shell-owner evidence
does not qualify the native owner. Artifact retention, diagnostic completeness,
workload success and acknowledged cleanup remain independent observations.
A failed service can release its exact workers, socket and source. Only the
live owner can issue the release proof. Readers may observe a retired
published endpoint when its producer and epoch match, even if the daemon or
workload failed. An unconfirmed wait, a terminal before readiness, or an
incomplete settlement cannot establish such a predecessor.

Every process edge in the extractor chain uses the crate's parent-death
contract. Killing a caller, frontend, or daemon must reap its frontend or GHC
worker descendants; process-tree ownership is not delegated to test scripts.
Retirement controls keep the client transport open until they observe the
worker's owned exit. Client EOF is an independent termination cause and cannot
establish that unsafe cleanup retired the worker.

## Wire boundary

Compiler stdout and stderr share a 16 MiB response payload budget. Frame
lengths are checked before allocation in direct and daemon transports; oversized
accepted responses remain indeterminate and cannot be replayed. The worker
checks capture file sizes before reading them and returns a bounded infrastructure
failure for oversized or changing captures, without truncating successful data.
Rejected captures retain a raw stderr head/tail sample with measured sizes,
retained-byte counts and truncation metadata inside the actual remaining response
allowance. Failure diagnostics take priority; zero remaining payload still permits
a failed terminal frame, never a successful typed response.
Compiler artifacts remain file-backed. This bounds response materialization;
temporary capture files can still grow while the request handler runs, and fixed
metadata subprocess probes do not use the framed response budget.

In addition to `blake3`
for immutable endpoint identity, it uses the workspace tracing stack because
the compiler CLI owns daemon process observability. Its wire formats are small,
versioned, and implemented in-repo. Keep framing and field validation here;
keep compiler interpretation in the Haskell worker.

Unix socket and bound stdio requests carry two little-endian u32-length
frames, first the raw cwd and then one binary `ExtractRequest`. Daemon
preflight returns `TPDPI006`. A one-shot Unix request uses `TPDRQ003` and
a daemon transaction uses `TPDTR009`. These versions extend only the failure
path. An accepted transaction can receive tag 7 followed by its epoch and
admission ID before any worker event. A one-shot failure without a report
uses `TPDF0001` followed by this same event or a worker retirement.
Earlier readers refuse either extension without producing an output.
A direct frontend bound through
`--compiler-endpoint-v2` announces `TPCID003` and accepts `TPDTR008` for
transactions. Both endpoints require matched peers. The resident worker loop
uses the same body after placement. Only the process command line carries
the worker marker and hex payload or parses human arguments.

Client ingress keeps the 16 MiB logical request allowance. It charges raw cwd
bytes, the CLI marker length and two bytes per encoded request byte. The same
calculation bounds borrowed World inputs and file offers before allocation.
The worker loop checks the actual cwd and binary request lengths after placement.

Ingress decodes one `ExtractRequest` for grant issuance, mode selection,
diagnostic correlation and product placement. `ingress_argument_bytes` counts
binary request bytes. Correlation hashes the same two frames, preserving raw
cwd and field order and replacing only the grant with its default.
Compute it before late product placement; emitted worker bytes retain the admitted
grant and physical paths. Scalar preparation events account ingress decoding,
grant issuance, correlation and worker encoding, including work before the physical
request span. They retain no request bodies. Standalone request events declare
an execution layer at their issuing observer instead of relying on a parent span.
Preparation uses its own layer and the issued daemon epoch/admission/ordinal;
worker encoding retains that owner while overriding its enclosing physical layer.
The observer retains preparation stages and costs separately, matches their exact
request/correlation owner, and keeps unknown ownership or omitted samples incomplete.
Worker encoding is included in service timing and is not additive execution time.

Encoded request fields are transport data until operation admission. Admit one
operation before its compiler or artifact I/O, and dispatch on that admitted sum
rather than flag precedence. Activation preview refines a turn, inspection queries
share one inspection operation, and declaration operations carry their manifest
and output together. Common compiler context does not select another operation.

When adding a request field:

1. add it to the typed Rust request;
2. update the versioned encoder and Haskell decoder together;
3. make invalid combinations unrepresentable in Rust where practical;
4. test the round trip and the worker behavior;
5. avoid adding a second textual protocol for the same operation.
