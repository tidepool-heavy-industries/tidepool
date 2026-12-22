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
