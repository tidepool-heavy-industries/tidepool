# Following a notebook cell

A notebook run has three independent outcomes. The compiler may have released
its lane, the actor may have performed effects, and the session may have
published names. No one of these facts establishes either of the others.

| Question | Source of truth | What survives a pause |
|---|---|---|
| Is this a retry? | Actor admission and the original `WorkbenchRequest` | Execution ID and exact request, including arguments and checkpoint coordinates |
| Can a compiler accept work? | Daemon admission owner | A waiter holds its connection and hint. Acceptance assigns a specific grant |
| What can run? | Toolchain `CellProgram` | Ordered steps tied to one checked cell and its reservation |
| What is live? | Runtime scope and codegen binding table | Selected source instances, native images and rooted values |
| What happens next? | Actor `WorkbenchRunAdvance` | A complete response or the state needed to resume a unit, fragment or hook |
| What becomes visible? | Session publication owner | Certified binding updates together with any accepted declarations |

## Following a name through the session

1. [ScopeVersion](../tidepool/runtime/src/session/persistent.rs) identifies
   one issued revision. Two proposed changes can have the same epoch.
   [PrivateExecutionAdmission](../tidepool/runtime/src/session/admission.rs)
   keeps the public basis and the private scope together for the execution.
2. The [binding table](../tidepool/codegen/src/binding_table.rs) records
   which binding wins each name. An older binding can still supply a captured
   closure after a newer binding wins. An immutable snapshot describes this
   selection. The scope and its leases keep the selected values alive.
3. The compiler checks the cell as a whole. The runtime reserves one item at
   a time against its `RuntimeCheckedPrefix`. Completing a binding advances
   that prefix so a later item in the same cell can use the value. A mounted
   request input has its own owner and lifetime.
4. [FrozenWorldExecution](../tidepool/runtime/src/session/paired_publication.rs)
   fixes the completed writes. If another cell publishes first, a retry can
   recheck the merge against the new public state. It cannot rerun effects
   or substitute a different private selection.
5. On restart, a lost heap value still [shadows older definitions](../tidepool/runtime/src/session/lexical_projection.rs).
   For example, if a notebook bound `id`, an unqualified reference cannot
   silently fall back to Prelude after recovery. Generated helpers must use
   closed terms or their own qualified imports. A later published definition
   can take over the name.

## Sharing a declaration's environment

A declaration captures a reference to the
[lexical graph](../tidepool/codegen/src/binding_table/source_domains.rs)
visible when it was checked. Suppose `E` captures `D` and the notebook can
also reach `D` directly. Both paths can share a frozen record. A later
choice of a native value through `E` changes only that path. A World
continuation shares the original slot identities, while a lexical fork
starts a new set. A snapshot alone keeps no native slot alive.

Visit each distinct record once when checking the graph. Follow a specific
path when resolving a name. Enumerating every path to produce an inventory
can turn a linear sequence of declarations into exponentially many entries.
The [native machine](../tidepool/codegen/src/prepared_program/machine/native_slots.rs)
checks each requested path and acquires each physical export once. If a
request rolls back and another selects the same export again, the later
installation has its own receipt. A sibling publication must preserve it.

## What a resumed actor can rely on

The [committed root](../exomonad/actor/src/resident_actor.rs) pairs its
readiness with the declaration tip and the number of unavailable bindings
in that scope. The [host](../exomonad/host/src/actor_host/embedded_harness.rs)
includes this summary on the next model request for a resumed conversation.
It does not wake the actor or append a turn. A failed response leaves the
notice pending until the provider store records a completed response.

Use the `recovery` view of `status` for the current declaration tip, lost
binding names and their original identities. Use `bindings` for values
available now. The views follow the same name selection as compilation.
Two captured scopes can have the same restored declarations and different
unavailable names. Store readiness is a separate observation.

The operator's `status.json` records a conversation transfer only after
the Store and journal confirm it. The predecessor identifies the last
conversation owner. An interrupted startup can leave a newer journal entry
or notebook manifest. A transfer alone does not establish interactive
readiness or permission to resume an interrupted operation.

An interrupted effect can have changed the outside world even if none of
the cell's names was published. Check the operation and its external result
before deciding what to do next. A new input can be admitted while unresolved
effects still prevent the conversation from continuing.

## Where to change behavior

**Add a notebook form** at the Haskell classification and World boundary.
A resident expression carries its own body. Its support imports and helpers
supply the environment. Put type declarations in captured modules. A shipped
checker may also check a standalone file, so its identity cannot tell you
where the body lives.

**Change how a step executes** at the toolchain seal and runtime consumers.
A declaration extends lexical scope. A checked pure discard advances the
prefix without evaluating its expression. An executable carries the native
item, turn and products together. The runtime still checks that the exact
reservation, scope and source generation are current. Compilation alone
cannot establish those live facts.

**Add a suspension point** in the actor driver. Return the pending operation
with its continuation. The scheduler takes ownership until it delivers the
matching result or abandons the work. Keep the request unchanged throughout.
A tool argument is data even when it looks like Haskell. A prepared cell gets
its item text from the checker, including when an after-tool hook resumes.

**Change what survives execution** at private prefix completion and paired
publication. Consider a cell that binds a name, performs an external command
and then fails. Its receipt must retain the command outcome even though the
name stays private. An accepted terminal reply has a separate rule. Once its
actual root retires, only the authenticated completed prefix can publish.
A metadata retry must carry the same declaration and binding decision.

## Failure cases worth preserving

* Close a compiler transaction after a timeout before the first event byte,
  then repeat midway through a frame. Only the former still has a known
  boundary from which to read retirement evidence.
* Resolve identical literal bytes under two different package interfaces.
  Both fresh and retained native installation must check the producer.
* Register the same local keys in two independent binding tables. Rolling
  back with the other table's receipt must leave both selections intact.
* Run the actor notebook contract tests through the real compiler. Check
  that cancellation leaves the prior public names usable and the interrupted
  cell's private names unavailable.
* Stop a host after a file append and before the notebook form that follows
  it can finish. Reopen the same run and verify the prior public scope, the
  interrupted operation, a single append and refusal to continue while the
  effect outcome is uncertain.
