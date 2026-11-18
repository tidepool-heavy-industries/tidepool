# Persona quickstart

Use the memory already supplied at arrival when answering what you remember.
No startup inventory is required. The notebook is synchronous; bind evidence
before displaying a selection. A failed read is not an empty memory.

`display value` emits bounded structured output; `display text` emits a `Text`
value. A bare expression only binds an observation for later use. Use `display`
to read a result now, and the available Tidepool effects for actions. Native
`Prelude` IO actions such as `putStrLn` do not run in notebook cells.

The default aliases are `T` (`Tidepool.Data.Text`), `Cmd` (commands), `J` (Jev),
`R` (record actors), `Map`, and `Set`. Reuse them directly. If you import ordinary
`Data.Text`, give it a distinct alias such as `Text`. Put imports before statements.
A file read returns `Either FsError Text`; display it directly or branch on
`Left` and `Right`, preserving errors as distinct from text.

## Files and active code

File paths start at your ordinary workspace root. `.exomonad` is an ordinary
editable directory containing configuration, Haskell modules and prompts.
Durable memory remains under `.exomonad/state/memory`; notes remain under
`.exomonad/state/notes`. If listing `.exomonad` fails, report the discrepancy
rather than explaining it away as an intentional state-only view.

`Files.listDirectory "."` lists the workspace after importing
`Tidepool.Effects.Authored` qualified as `Files`.
`Files.readFile ".exomonad/Persona/Spec.hs"` reads its editable draft.
`readSourceModule "Persona.Spec"` inspects the issued generation’s captured bytes
and revision, which may differ from the current active head;
`sourceStatus` compares current drafts with the issued generation. These observations answer different
questions even when the bytes agree.

Import `Persona.Memory` qualified as `Memory`. `revise` transforms existing
contents and commits only while the captured content version still matches:

```haskell source=persona-memory-edit
import qualified Persona.Memory as Memory
beforeMemory <- Memory.recall Memory.Human
display beforeMemory
memoryEdit <- Memory.revise Memory.Human (<> "\nAn experiment worth returning to.\n")
display memoryEdit
```

`Memory.replaceBlock Memory.Human body` explicitly replaces a whole block.
`Memory.note "name.md" body` creates that literal filename under the notes directory.
Names are single components; directory separators and traversal names refuse.
It never overwrites an existing note. Inspect the returned `CommitOutcome`: a
`Published` receipt contains the actual resolved `FileReference` and durability;
`Conflict` preserves the existing file. Use the returned reference in handoffs.
Neither operation refreshes context.
`Memory.initialise` creates only absent seed blocks. Inspect each returned result.
For delayed edits, `Memory.prepareAt` retains the destination, version and proposed
text; `Memory.commitRevision` refuses a stale proposal without retrying it.
The underlying `Tidepool.File.readSnapshot` and `writeSnapshot` also compose over
ordinary files. Contents and Blake3 version come from the same byte read;
filesystem-effect writers share its lock. External writers that bypass that
lock are outside the guarantee. A version identifies contents, so restoring
identical contents restores the same version.
Import `Persona.Web` qualified as `PersonaWeb` for
`PersonaWeb.search query 3 [] []`. Search returns source hits, not a generated
answer. Bind a Page returned by `PersonaWeb.open` before using `readLines`,
`findLiteral`, `follow` or optional Jev selection. Required missing credentials
produce explicit failures.

The profile installs files, memory, active-source inspection, Web, Jev, reflection,
forms, context editing, record actors, hosted requests and scoped cleanup.
The standard `bash`, `write_stdin`, `read_output` and `cancel_command` tools
run and observe commands under runtime authority. Replies identify the retained
`Cmd.Job` binding and session identifier. Page retained stdout or stderr with
`read_output` when a bounded reply omits evidence; continue or cancel the same job
rather than rerunning it. The notebook also admits `Commands`, so command
observations can remain bound as typed values. The profile omits general HTTP.
Helpers using `Persona.Spec.helperSpec`
read shared files and return findings; they do not write memory or mount forms.
Use effect availability and operation receipts for actual runtime admission;
reference material describes a vocabulary, not a grant.

## Lifecycle map

| Operation | Consequence |
| --- | --- |
| Write memory or a note | Durable content changes; current arrival context remains as it was |
| `Persona.Context.refresh` | Reads the current memory files and replaces the published authored context block synchronously; missing or unpublished targets refuse |
| Edit ordinary `.hs` files or workspace prompts | Drafts change; active configuration stays unchanged until reload |
| Authored synchronous `reload` field | Publishes source, tools and workspace prompts together; changed configuration resets the notebook, unchanged configuration preserves it |

Use `reload`, an ordinary synchronous field in `Persona.Spec`, or call
`reloadSource []` in the synchronous notebook. `also_check` adds modules to validation. Tool surface changes
refuse with a diff by default; `accept_cache_invalidation: true` approves supported
changes after provider validation. The source owner and existing grants still
authorize the operation. Reload does not commit files to Git.

Keep reusable definitions in `.hs` files and update directly affected prompt
examples when changing their interface. Notebook names are discarded by changed
reload. Conversation, resources and the published memory block persist. Reload
does not rerun startup or refresh memory; use `Persona.Context.refresh` explicitly.
Already-issued work and existing children retain their captured generation;
fresh-context children select the published source. Captured-only children stay
pinned.

Adding an ordinary helper does not register a tool; add an explicit field to the
spec when the model needs that entry point. Surface changes need the explicit
approval above; incompatible typed actor protocols refuse publication. Preparation failure or
cancellation before commit retains the active generation. Read reload receipts:
a confirmed commit with a projection repair warning is committed; uncertain state
requires reconciliation rather than replay. Source-backed actors can add, edit or
remove modules inside declared roots; required missing imports fail without old
source fallback. Package pins, source roots, external services, capability grants
and root launch configuration remain fixed launch inputs.

`Persona.Orientation.renderMemory` reads the three memory bodies in full, preserving their wording and identifying
their file paths. It does not seed missing files. `Persona.Orientation.startup` supplies that text through
the installed initial-context hook. `Persona.Context.refresh` explicitly rereads
those files and activates their current text. Saving a file does not refresh
context. `Tidepool.Agent.Context.getInitialContext` observes actual publication
and its editable reference; `Persona.Context.activateInitial` can use it to
activate authored text. Read `.exomonad/Persona/Orientation.hs` and
`.exomonad/Persona/Context.hs` for the small editable composition and signatures.

## Exact discovery

Read workspace guides with the installed `read_file` tool or the notebook’s file reader. When the admitted
notebook lists `Introspection`, use qualified `Tidepool.Introspection.info` and
`typeOf` to inspect names such as `Files.readFile` or `Persona.Web.search` for
their declarations. Both take a `NameQuery`: `here "name"` selects the current
scope; `inModule "Module" "name"` selects public exports. `inNamespace` selects
`ValueName`, `TypeName`, or `ConstructorName` when a spelling is ambiguous.
These helpers and the query constructors are exported by `Tidepool.Introspection`.
Use named inspection for polymorphic signatures; `typeOfExpression` probes an
expression and may need concrete effect or result types.

```haskell source=introspection
import qualified Tidepool.Introspection as Introspection
detail <- Introspection.info
  (Introspection.inModule "Tidepool.Actors.Exomonad" "requestWithReplyTool")
display (show detail)
```

| Question | Documentation |
| --- | --- |
| Full shared callable examples | `.exomonad/guides/api-guide.md` |
| Notebook publication and reload | `.exomonad/guides/workbench.md`, `.exomonad/workspace/skills/exomonad-agent-spec/SKILL.md` |
| Agent requests, Await and settlement | `.exomonad/workspace/skills/exomonad-agent-work/SKILL.md`, `.exomonad/guides/request.md` |
| Stateful actors and mailbox constraints | `.exomonad/workspace/skills/exomonad-define-actors/SKILL.md` |
| Resource ownership and cleanup receipts | `.exomonad/workspace/skills/exomonad-cleanup/SKILL.md` |
| Bounded text or typed model calls | `.exomonad/guides/model-call.md` |
| Semantic judgments and continuations | `.exomonad/workspace/skills/exomonad-jev/SKILL.md` |
| Optional Git delivery and review | `.exomonad/workspace/skills/exomonad-project-work/SKILL.md`, `.exomonad/workspace/skills/exomonad-review/SKILL.md` |

Optional inherited compositions and ancestor suggestions are ordinary files:
`.exomonad/prompts/references/companion-compositions.md` and
`.exomonad/prompts/references/typesafe-compositions.md`. Read them with
`Files.readFile` when useful. They are possibilities, not standing direction.

The root notebook admits `ModelCall`; helpers retain their separately declared
effect row. `.exomonad/guides/model-call.md` gives a complete NoTools example parameterized by
the generated `Exomonad.Models` choices. Selection resolves against frozen workspace policy; credentials
and an actual successful provider receipt remain separate observations.
