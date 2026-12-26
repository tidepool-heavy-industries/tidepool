# Contributor workflow

For this crate's ownership boundaries and invariants, see [CLAUDE.md](CLAUDE.md).
See [lifecycle-tests.md](lifecycle-tests.md) for the distinction between
publication component controls and hosted Reload qualification.

Inspect focused tests beside the request, workbench, or lifecycle module, then
run `just tests exomonad-actor` to find the owning test target. The actor's
unit tests belong to `//exomonad/actor:exomonad_actor_pure_tests` or
`//exomonad/actor:exomonad_actor_owned_tests`. To run a single case with
its declared resources, use the corresponding label.

```sh
swarm-build just test //exomonad/actor:exomonad_actor_pure_tests \
  --exact after_tool::tests::malformed_annotation_fields_are_refused --expected-count 1
```

The family fixes compiler/runtime inputs, isolation and watchdog policy. Compile
changed consumers and cover failure/cleanup paths as well as successful replies.
Selectors narrow membership; they do not supply compiler, delegation or ignored
case overrides.

Stateful fixtures must make their established lifecycle state explicit. Check a
helper's production calls and postconditions before repeating admission,
publication, or settlement in its consumer. A test of a transition starts before
that transition; a test of later behavior reuses the already-issued result.
When a fixture migration breaks this contract, inspect its other callers and
keep a real-owner control proving that a duplicate transition refuses without
replacing the original result or preventing subsequent valid use. Do not make
production transitions permissive to compensate for duplicate test setup.
Positive private-admission probes must enter through the production compiler-world
or source-transaction owner. A machine checkout alone does not supply source
authority. Keep deliberate pre-admission refusal probes separate, and check which
generated history families actually reach each fixture transition.

For private notebook policy, source reload, or settlement changes confined to
this crate, compile the actor's test configuration and the hosted consumer:

```sh
swarm-build just build //exomonad/actor:exomonad_actor_unit_tests \
  //exomonad/host:exomonad_host //exomonad/host:exomonad_host_unit_tests
```

The normal actor and runtime libraries build transitively. Changes to public
interfaces, upstream runtime or facade code, host CLI code, or integration tests
also require their affected consumer checks.

Then run the focused notebook selection:

```sh
swarm-build just test //exomonad/actor:actor_notebook_contract_tests
```

This target selects notebook contract cases from `//exomonad/actor:actor`.
The family owns the rooted compiler service, World inputs and process isolation
for the actor integration executable. The cases install source-selected notebook policy and
check acknowledgement, cancellation, reload refusal, uncertainty and cleanup
through the real actor. Unit-only checks do not exercise dynamic preparation or
the installed tool surface.

To run one of those cases with the same inputs, use its exact name.

```sh
swarm-build just test //exomonad/actor:actor_notebook_contract_tests \
  --exact resident_local_actor::reload_progress::invalid_authored_reload_arguments_release_the_invocation \
  --expected-count 1
```

Retain actual discovery and executed counts; an invalid selector or runner
argument refusal executes zero tests and is not a test pass.
