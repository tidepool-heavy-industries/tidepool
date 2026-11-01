# tidepool-protocol — effect and control schemas

This std-only leaf owns effect schemas, nominal external references, ModelCall
control envelopes and their generators. Runtime/resource interpretation belongs
to consuming crates. External references own Haskell identity, Rust binding and
an optional leaf module imported by Core. Companion helper imports remain separate.

Native consumers depend on `//bridge/protocol:generated` artifacts. The generator
requires `--output-root` and validates the output roster supplied by the build.
Use `--list` to update `build/protocol/outputs.txt` when schema output membership
changes. Source refreshes and committed snapshots do not authorize native builds.
The production MCP composer exports Core/Authored/Effects through
`//bridge/mcp:effects_generated`; reuse it for Haskell consumers.

After changing schemas or generator projections, check tracked mirrors with
`just build //bridge/protocol:snapshots_check`. It compares the exact declared
generator output against separate tracked source inputs; `just verify` and
catalog-source preparation require the same check. Refresh is an explicit writer:
`scripts/protocol-snapshots.py --generator EXACT_BUILT_GENERATOR --refresh`.
Commit the resulting mirrors with their schema change. Never edit generated
snapshots by hand or weaken the frozen source comparison.

Supporting data types may explicitly opt in to structural Haskell display. The
owner generates Generic and Display together; the existing generic renderer
retains lazy fields and expansion. Keep capability-bearing types opaque. Display
metadata does not change JSON or Rust wire codecs.

`tuple_display.rs` also projects the finite boxed-tuple family into the module
that owns `Display`, using `src/templates/Display.hs.in` for its handwritten body.
Keep the existing structural and budget renderers shared across arities. The
compiler suite checks the selected bound against pinned GHC; pure display tests
consume actual typed tuple fixtures through the normal source projection.

Validation includes schema checks, compiled Rust codecs, and the three real GHC
consumer/codec tests in `bridge/mcp/tests/generated_surface_contracts.rs`.
A refusal first establishes a valid compiled or decoded control.

`actor_profiles.rs` owns nominal actor/tool effect keys, defining module/type
identity, delegability and ordered default profiles. Its projections supply
Rust and Haskell sums, reflection and row witnesses; runtime interpreter
support and resource grants remain independently observed. External nominal
entries use `ExternalType`, including handwritten Replies and Watches.
Declaration origin distinguishes generated Core schemas, MCP's handwritten
FsRead/FsWrite definitions and external modules. A defining module alone does
not identify the declaration producer; real GHC reflection validates emission.
The legacy Rust `Forks` spelling remains decodable/re-encodable for retained
contracts, but has no nominal Haskell identity, witness, default membership or
installed interpreter. Authored launch uses AgentLaunch.

ModelCall, ForkAgent and SpawnAgent have one nominal entry per applied model
family. Catalogue identity includes the defining nominal arguments; rendered
row text is a compiler input, never an authority key. Core's indexed
`FamilyWitness` is nominal and every family operation carries it through the
erased STG boundary. The shared Rust decoder supplies explicit family metadata
to the runtime owner, which checks concrete model grants.
