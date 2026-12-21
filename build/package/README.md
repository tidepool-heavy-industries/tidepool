# Local runtime inputs

`//build/package:local_runtime` builds the source-backed runtime for this server.
It selects one native profile and owns the host, view helper, compiler frontend
and worker, stdlib and actor sources, web assets, runtime commands and pinned
starter Git resource. It has no libtest, browser automation driver, test fixture,
prepared catalog or reusable workspace-deployment dependency. Portable shipping
is deferred.

Configure the checkout's pinned tools and retain them through the repository's
normal configure entrypoint. `--tests` selects test tools when running controls;
`--browser` is not required by the local runtime. Use the admitted build slice:

```sh
swarm-build bash scripts/buck2-configure.sh --tests
swarm-build just --set native_profile production exomonad-build
swarm-build just --set native_profile production exomonad-init \
  --workspace /absolute/persona-workspace --session persona --no-attach
```

`just exomonad-run COMMAND...` enters that same local action. For example, `new`
uses the declared pinned Git resource locally; existing Persona workspaces and
memory remain ordinary authored inputs. There is no operator preparation,
freeze or qualification-descriptor step. Workspace `init` captures source for a
new run; same-run restart reopens its retained source and runtime inputs.

## One local input owner

`native_runtime.bzl` declares the action. `native-entrypoint.sh` invokes the
existing `qualification.py exec-local-runtime` owner, which verifies the local
record and executes its host directly. This historical filename also owns the
compiler package-source lifecycle; there is no parallel runtime issuer.

The local record is `share/exomonad/runtime-inputs.json`, schema 1,
`kind = exomonad-local-runtime`. Its canonical root, selected profile, program
hashes, source/assets inventory, issuer and environment form one input contract.
`EXOMONAD_RUNTIME_INPUTS` names that record. The native host checks this selection
against its executing bytes before run admission.

The action issues compiler authority at its output path. That output disables
Buck's content-based relocation, and the action runs locally without cache
uploads: absolute checkout-bound records cannot move between published roots.
The strict record checks remain the same for action outputs and retained runs.

At run admission, the host invokes the record's declared Nix Python and issuer:

```sh
PYTHON -I QUALIFICATION retain-run-runtime \
  --runtime LOCAL_RECORD --run-root RUN_ROOT --expect-host CURRENT_EXECUTABLE
```

The owner verifies the local selection and running host, copies the four programs
into permanent `RUN_ROOT/bin`, then invokes `declare_compiler_service_source`
with those final frontend and worker paths. It retains the complete provider,
profile, record, configuration and seal under `RUN_ROOT/compiler-service` and
publishes the issued authority at `RUN_ROOT/compiler-deployment.json`. It copies
runtime sources/assets/starter resources and issuer code under `RUN_ROOT/runtime`.
No path-bound compiler record is patched or relocated.

The existing `pin_nix_closure` owner retains the complete package-source closure,
runtime tools and loader roots independently of service epochs. A durable plan
precedes root registration. Registration receipts and the input inventory are
retained before atomically publishing `RUN_ROOT/runtime-inputs.json`, schema 1,
`kind = exomonad-run-runtime`. Partial failure retains inputs, plans and roots;
it does not publish a successful admission or authorize deletion.

`verify-run-runtime --run-root RUN_ROOT` verifies the original record and returns
the compact launch view. Restart never redeclares compiler inputs, follows newer
Buck products or reconstructs selections from ambient compiler variables.
The compact JSON view contains `schema`, `run_root`, `issuer`, program paths,
`environment` and `compiler_deployment`. Runtime command failures return a JSON
`runtime-input-error` with `InvalidInputs`, `Io` or `Command` cause class. Credentials
are absent from both records and the closed environment projection; provider
credential references and dispatch environment keep their existing owner.

## Compiler package source

`declare-compiler-service-source` remains the single issuer for actual matched
frontend, worker, GHC libdir and runtime tools. It captures expanded package facts,
validates immutable Nix inputs and loader dependencies, and seals its provider,
profile, source record and launch configuration. The declared configuration is
an expectation; actual service acquisition, worker boot and readiness issue the
runtime association.

The immutable `TPSPF002` profile seals the GHC capture, the Nix closure and a
sorted table of regular `.hi` routes. Each row names the exact GHC unit, its
zero-based import directory index and the relative interface suffix. Declaration
checks every alias hop against the same closure before including a route. An
unqualified leaf remains observation-only. The worker hashes selected interface
bytes on demand. The 16 MiB control-file limit covers the entire profile. The
GHC facts identity is unchanged, while the service source seal covers the whole
profile. Regenerate older declarations before starting a new service.

Each compiler epoch retains its separate acquisition plan, immutable imported
profile and registered roots through the existing acquire/settle/release protocol.
Do not move or reuse those roots as run-retention receipts. The run's roots live
until run retirement, including while no compiler epoch exists. Retained original
profile bytes allow the same acquisition owner to import the exact profile again.
Complete parent retirement remains required before service-source release.

Rooted source admission rejects ambient `LD_LIBRARY_PATH`, `LD_PRELOAD` and
`LD_AUDIT`. Immutable Nix Python and package/profile objects remain required;
canonical run-local compiler binaries, provider code and source records are
supported. Local deployment does not weaken those distinctions.

## Profiles and verification

Production selects O3 first-party Rust and O2 GHC. Fast-dev leaves host/libtest
at O0 while optimizing selected hot libraries; its poll-stack behavior differs.
Use production for the live DeepSeek-primary handoff with ordinary CLI thread
policy. A hosted test's explicit larger stack does not prove default CLI safety.
Profile changes have independent action keys; warm fast-dev products do not
establish production build time or disk requirements.

Run the smallest affected controls through the declared targets:

```sh
swarm-build bash scripts/buck2-run.sh test //scripts:local_runtime_tests
swarm-build bash scripts/buck2-run.sh test //scripts:native_runner_tests
swarm-build bash scripts/buck2-run.sh test -c tidepool.profile=production \
  //build/package:local_runtime_entrypoint_test
```

The local runtime controls include mutation/refusal, final-path compiler issuance,
missing-root refusal and reopening after deleting the original action and source
inputs. Package-source controls preserve acquisition, partial registration,
uncertainty, release and actual provider child lifetime. Generic native test
runner/reporting controls remain separate from runtime startup.
The entrypoint control executes the actual published wrapper and reaches native
CLI help. It detects action-publication path mismatches; it is not live-provider
or actor-startup acceptance.

A built action, validated record or model-free test does not establish a live
coding trial. Retain the actual production source/profile, DeepSeek configuration
without credentials, file effects, typed helper replies, executed checks, diff,
continued interaction and truthful shutdown/restart evidence.
