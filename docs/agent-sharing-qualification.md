# Qualifying types and values shared by agents

Use the matrix to select a witness for the boundary being changed. Each row describes an acceptance condition. A campaign records which conditions it actually exercised on a given revision.

| Boundary | Positive observation | Control |
| --- | --- | --- |
| Nominal request input | A child reads an active request using the type that its parent issued, then settles the request with the expected reply. | Read that same request through a different declaration with the same spelling and layout. The host must report `RequestTypeMismatch`, and the original request must still settle exactly once. |
| Local declaration under an incoming request | A recipient declares a type with the same name as an incoming type. Its own constructor typechecks in the declaring cell, the next cell and the reopened notebook. | The sender's qualified declaration stays accessible while the request is active. Withdrawing the request drops request-only names and preserves the recipient's declaration. |
| Finite compiler transport | Follow each selected parent group through its exact child group to its leaf. Decode the emitted original-binding resolutions and historical groups before and after reopening the declaration context. | Give the unselected child group its own valid edge to a different leaf. Switching the selected group switches the emitted resolutions and groups. Direct selection of a hidden leaf's native source refuses. |
| Historical and current Worlds | In its published World the historical reader returns 41. In a separately published World the current reader returns 99 and the alternate branch returns 74. Repeat all three observations after removing producer outputs and reopening both Worlds. | Offering the current module to the historical World must produce the typed owner conflict. Each current call selects its own leaf and excludes the other group. |
| Retained function in a resident session | Capture data and a function, replace the function declaration, then force the retained and current values. Compare observable effects with the pinned GHC run on each cold replay. | Insert an ill-typed replacement before forcing. Check the authored type error, the surviving publication and the absence of effects from the rejected cell. |
| Retained function across actors | A producer replies with data and an effectful function. An observer retains them, the request owner forgets the response, and the observer applies the function. | Check both the command arguments, which depend on the captured data and function body, and the actor that owns the resulting command. |
| Two request owners, one worker | Two owners issue different request IDs to one actor. A watcher can still force the surviving reply after the other request is cancelled or its owner retires. | Cross-owner operations refuse and the distinct scalar values identify which response survived. The generated histories also exercise loss of a ready or forgotten response root. |
| Hosted shared worker | Keep both owners' requests outstanding at the same worker. Locate its pending form through the operator API and submit that exact mount. | Check the pending, foreign-owner and stale-handle refusals, then consume the survivor, issue the same input under a new request ID and check actor cleanup. |
| Live overlap at a shared worker | In `shared_worker`, root and relay both hold pending requests of the same type to the same worker. Match each returned value to its issued request ID. | Attempt to forget a pending response, then forget a settled response. Verify the other response remains usable. Issue the same input again and verify the fresh request ID. |

## Reproduce a component witness

Run one named case through its owning family. The exact filter and expected count make a misspelled or moved selector visible. See the [build and test guide](swarm-builds.md) for toolchain and checkout setup.

```sh
swarm-build just test-native "$family" --exact "$selector" --expected-count 1
```

| Witness and source | `family` | `selector` |
| --- | --- | --- |
| [Nominal request input](../exomonad/host/src/actor_host/documentation_tests.rs) | `//exomonad/host:exomonad_host_hosted_tests` | `actor_host::documentation_tests::current_request_distinguishes_same_spelling_and_layout_across_generations` |
| [Local declaration under a request](../tidepool/runtime/src/session/world_cell_test_support/source_hidden_join.rs) | `//tidepool/runtime:tidepool_runtime_owned_tests` | `session::resident::world_cell_test_support::source_hidden_join::fresh_child_declaration_keeps_its_type_after_request_facade_withdrawal` |
| [Finite transport](../tidepool/toolchain/src/certified_products/tests/publication_request_history.rs) | `//tidepool/toolchain:tidepool_toolchain_owned_tests` | `certified_products::tests::publication_request_history::finite_transport_follows_only_the_selected_original_binding_branch` |
| [Historical and current native calls](../tidepool/runtime/src/session/turn_scaling_tests.rs) | `//tidepool/runtime:runtime_historical_original_recovery_test` | `session::turn::scaling_tests::historical_and_current_originals_execute_on_their_issued_worlds_after_recovery` |
| [Retained function in a session](../tidepool/runtime/src/session/typed_segment_tests.rs) | `//tidepool/runtime:tidepool_runtime_owned_tests` | `session::turn::scaling_tests::typed_segment_tests::retained_function_and_redefined_body_survive_a_rejected_edit_on_cold_replay` |
| [Generated cold and warm capture histories](../tidepool/runtime/src/session/typed_segment_tests.rs) | `//tidepool/runtime:runtime_typed_segment_semantic_tests` | `session::turn::scaling_tests::typed_segment_tests::generated_capture_histories_match_ghc_cold_warm_and_recovery` |
| [Fixed capture history](../tidepool/runtime/src/session/typed_segment_tests.rs) | `//tidepool/runtime:runtime_typed_segment_semantic_tests` | `session::turn::scaling_tests::typed_segment_tests::deterministic_capture_history_matches_ghc_cold_warm_and_recovery` |
| [Retained function across actors](../exomonad/host/src/actor_host/command_jobs_tests.rs) | `//exomonad/host:exomonad_host_hosted_tests` | `actor_host::command_jobs_tests::extracted_effectful_closure_starts_work_in_receiver_after_response_release` |
| [Shared worker lifecycle](../exomonad/actor/src/request/sequence_tests.rs) | `//exomonad/actor:exomonad_actor_owned_tests` | `request::sequence_tests::generated_request_lifecycle_matches_observable_model` |
| [Shared worker mutation controls](../exomonad/actor/src/request/sequence_tests.rs) | `//exomonad/actor:exomonad_actor_owned_tests` | `request::sequence_tests::generated_histories_shrink_missing_ready_and_forgotten_root_mutants` |
| [Shared worker through the hosted operator](../exomonad/host/src/actor_host/scripted_recursive_acceptance.rs) | `//exomonad/host:exomonad_host_hosted_tests` | `actor_host::scripted_recursive_acceptance::production_shared_worker_isolates_simultaneous_request_owners_and_replay` |

## Reproduce the packaged workflows

The [campaign runner](../scripts/qualify-agent-sharing.py) schedules the four established topologies and `shared_worker`. Build the independent production receipt on the selected clean checkout. Run the campaign with that receipt, the private provider configuration and the seed. Use the same inputs and directory when resuming a campaign.

```sh
swarm-build python3 scripts/qualify-agent-sharing.py build --package "$package_receipt"
swarm-build python3 scripts/qualify-agent-sharing.py run \
  --campaign "$campaign" --package "$package_receipt" --config "$private_config" --seed "$seed"
python3 scripts/qualify-agent-sharing.py verify --admission "$admission" --evidence "$trial_dir"
python3 scripts/qualify-agent-sharing.py report --campaign "$campaign"
```

To resume an existing campaign from a newer coordinator, pass
`--workload-checkout /absolute/path/to/original/checkout` to `run`, `report`,
or `verify`. The checkout must still be clean at the original revision and own
the selected Buck package. Recovery executes the original slot, driver and
verifier from that commit. The report retains the original outcome and includes
`latest_capacity` when the current host owner has independently proved release
for an admitted run. A failed attempt still counts as failed after release.

## Read the campaign evidence

The host adapter stages the Persona seed and scenario from the Git commit named by the production package receipt. The independent admission records the staged project commit and its bundled workspace pin. A completed trial needs the same staged project commit in its trial receipt to count as verified.

A component result identifies the source commit, exact family and selector, observed test count, exit status and retained log. For a deliberate mutation, retain the passing control and the failing assertion on the changed source. The observed failure should identify the distinction that the mutation removed.

A packaged live run also records the package identity, workspace revision, run ID, actor and request identities and terminal cleanup. Check the shared worker's identity on both issued requests and find the point at which both are still pending. In the other live scenarios, the diamond joins two sibling results, the relay transforms a leaf's reply, the callable crosses actors after a response is forgotten, and the fresh child authors a declaration using a parent's nominal type. Report the observed counts per topology, including unfinished trials, operator assistance and cleanup failures.

Campaign counts describe the original attempt. A stored pass must retain its scenario observation and the issued host generation in both the verification and `attempt_stop`. The report checks those fields before counting passes, including when it calls a frozen reporter. Verification checks the original stop receipt. If a later host starts under the same run ID, `latest_cleanup` reports that generation separately. A failed host can release its resources after publishing a valid answer. The verifier preserves both observations and excludes that attempt from the pass count. Loss of the original shutdown evidence makes a recorded pass unverified.

Each of six shuffled blocks contains all five scenarios. The runner admits up to two hosts concurrently and retains a slot when it fails. A resumed campaign settles previously attempted hosts before starting a new slot. The workflow has a 30-minute deadline and a separate bounded shutdown.

These tasks give the model specific Haskell operations. A passing slot ties those committed operations to the issued actors and requests, their observable results and confirmed cleanup. The autonomy check reconciles prescribed prompts and form submissions with the stopped operator journal. An agent may use a compiler diagnostic to correct its own cell and still pass. A separately issued operator input or control is reported as assistance. The per-topology token totals carry observed request counts so partial billing evidence stays visible.

Report open-ended sessions in a separate investigation with their own prompt, time budget, observations and cleanup. The fixed campaign denominator counts only its scheduled slots.
