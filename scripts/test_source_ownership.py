"""Verified test-only source ownership shared by build and check selection.

Only explicitly reviewed paths belong here. Unknown source remains production
input; moving a registered source into production requires removing its entry.
The named Cargo unit-test target owns these module and embedded fixture bytes.
Module obligations must occur in that target's selected rustc --test dep-info.
Fixtures are data owned by compiler inputs or runtime resources. Source
participation never supplies libtest names or execution counts.
"""
import re


def _ownership_table(role, declarations):
    """Reject repeated package declarations before any ownership is discarded."""
    owners = {}
    for package, sources in declarations:
        if package in owners:
            raise ValueError(f"duplicate test-only {role} ownership for package {package!r}")
        owners[package] = sources
    return owners


TEST_ONLY_MODULES = _ownership_table("modules", (
    ('exomonad-node', frozenset({
        'exomonad/node/src/command_resources/custody_tests.rs',
        'exomonad/node/src/inbox/history_properties.rs',
    })),
    ('exomonad-worktree', frozenset({
        'exomonad/worktree/src/journal_properties.rs',
    })),
    ('exomonad-tool', frozenset({
        'exomonad/tool/src/surface/properties.rs',
    })),
    ('tidepool-heap', frozenset({
        'tidepool/heap/src/static_region/properties.rs',
    })),
    ('tidepool-repr', frozenset({
        'tidepool/repr/src/execution_schema/encoding/legacy.rs',
        'tidepool/repr/src/execution_schema/encoding/tests.rs',
        'tidepool/repr/src/native_code/tests/properties.rs',
    })),
    ('tidepool-extract-cmd', frozenset({
        'tidepool/extract-cmd/src/diagnostics_tests.rs',
        'tidepool/extract-cmd/src/response_properties.rs',
        'tidepool/extract-cmd/src/worker_test_inputs.rs',
    })),
    ('tidepool-codegen', frozenset({
        'tidepool/codegen/src/prepared_program/machine/literal_manifest_tests.rs',
    })),
    ('exomonad-run-map', frozenset({
        'exomonad/run-map/src/fixtures.rs',
    })),
    ('exomonad-host', frozenset({
        'exomonad/host/src/actor_host/agent_spec_tests.rs',
        'exomonad/host/src/actor_host/background_command_example_tests.rs',
        'exomonad/host/src/actor_host/call_timing_tests.rs',
        'exomonad/host/src/actor_host/cell_compile_cost_tests.rs',
        'exomonad/host/src/actor_host/cell_model/tests.rs',
        'exomonad/host/src/actor_host/coherent_reload_acceptance_tests.rs',
        'exomonad/host/src/actor_host/command_jobs_tests.rs',
        'exomonad/host/src/actor_host/command_test_support.rs',
        'exomonad/host/src/actor_host/context_transaction_acceptance_tests.rs',
        'exomonad/host/src/actor_host/custody_tests.rs',
        'exomonad/host/src/actor_host/deepseek_offline_acceptance.rs',
        'exomonad/host/src/actor_host/documentation_tests.rs',
        'exomonad/host/src/actor_host/embedded_agent_spec_tests.rs',
        'exomonad/host/src/actor_host/embedded_cancel_receipt_tests.rs',
        'exomonad/host/src/actor_host/embedded_captured_unfold_tests.rs',
        'exomonad/host/src/actor_host/embedded_checkpoint_children_survive_later_failure_tests.rs',
        'exomonad/host/src/actor_host/embedded_checkpoint_children_tests.rs',
        'exomonad/host/src/actor_host/embedded_checkpoint_release_tests.rs',
        'exomonad/host/src/actor_host/embedded_command_tests.rs',
        'exomonad/host/src/actor_host/embedded_failure_projection_tests.rs',
        'exomonad/host/src/actor_host/embedded_idle_retirement_tests.rs',
        'exomonad/host/src/actor_host/embedded_notification_tests.rs',
        'exomonad/host/src/actor_host/embedded_operation_settlement_tests.rs',
        'exomonad/host/src/actor_host/embedded_pending_compaction_tests.rs',
        'exomonad/host/src/actor_host/embedded_recovery_tests.rs',
        'exomonad/host/src/actor_host/embedded_reflect_tests.rs',
        'exomonad/host/src/actor_host/embedded_restart_driver_tests.rs',
        'exomonad/host/src/actor_host/embedded_shutdown_tests.rs',
        'exomonad/host/src/actor_host/fresh_child_tests.rs',
        'exomonad/host/src/actor_host/harness_usecase_performance.rs',
        'exomonad/host/src/actor_host/hosted_test_context.rs',
        'exomonad/host/src/actor_host/hosted_tools_tests.rs',
        'exomonad/host/src/actor_host/invocation_lifetime_tests.rs',
        'exomonad/host/src/actor_host/jev_recording_reload_tests.rs',
        'exomonad/host/src/actor_host/jev_tests.rs',
        'exomonad/host/src/actor_host/m1_browser_process.rs',
        'exomonad/host/src/actor_host/m1_browser_process_tests.rs',
        'exomonad/host/src/actor_host/m1_browser_runner.rs',
        'exomonad/host/src/actor_host/m1_cancel_performance.rs',
        'exomonad/host/src/actor_host/m1_chat_projection_tests.rs',
        'exomonad/host/src/actor_host/m1_compiler_attribution_tests.rs',
        'exomonad/host/src/actor_host/m1_eight_actor_performance.rs',
        'exomonad/host/src/actor_host/m1_host_tests.rs',
        'exomonad/host/src/actor_host/m1_operation_timings.rs',
        'exomonad/host/src/actor_host/m1_real_host_late_output_tests.rs',
        'exomonad/host/src/actor_host/m1_request_reload_tests.rs',
        'exomonad/host/src/actor_host/m1_warm_cell_performance.rs',
        'exomonad/host/src/actor_host/native_prefix_publication_tests.rs',
        'exomonad/host/src/actor_host/observation_budget_tests.rs',
        'exomonad/host/src/actor_host/operation_identity_oracle.rs',
        'exomonad/host/src/actor_host/ordinary_demand_history_tests.rs',
        'exomonad/host/src/actor_host/persona_file_tools_acceptance_tests.rs',
        'exomonad/host/src/actor_host/prepared_display_tests.rs',
        'exomonad/host/src/actor_host/prepared_runtime_acceptance.rs',
        'exomonad/host/src/actor_host/recipe_checks/prepared_contract_tests.rs',
        'exomonad/host/src/actor_host/researcher_acceptance_tests.rs',
        'exomonad/host/src/actor_host/scaffold_admission_tests.rs',
        'exomonad/host/src/actor_host/scripted_recursive_acceptance.rs',
        'exomonad/host/src/actor_host/scripted_three_actor_performance.rs',
        'exomonad/host/src/actor_host/source_reload_tests.rs',
        'exomonad/host/src/actor_host/startup_context_acceptance_tests.rs',
        'exomonad/host/src/actor_host/startup_persona_acceptance_tests.rs',
        'exomonad/host/src/actor_host/terminal_transfer_tests.rs',
        'exomonad/host/src/actor_host/test_campaign.rs',
        'exomonad/host/src/actor_host/tests.rs',
        'exomonad/host/src/actor_host/workspace_admission_tests.rs',
        'exomonad/host/src/exomonad/production_restart_acceptance_tests.rs',
        'exomonad/host/src/exomonad/workspace/source_capture_tests.rs',
        'exomonad/host/src/operator/proxy/recovery_tests.rs',
    })),
    ('exomonad-actor', frozenset({
        'exomonad/actor/src/initial_context_properties.rs',
        'exomonad/actor/src/local_actor/reply_settlement_history.rs',
        'exomonad/actor/src/request/readiness/tests.rs',
        'exomonad/actor/src/request/result_tests.rs',
        'exomonad/actor/src/request/sequence_tests.rs',
        'exomonad/actor/src/request/test_support.rs',
        'exomonad/actor/src/resident_actor/capture_workspace_tests.rs',
        'exomonad/actor/src/resident_actor/source_slots_tests.rs',
        'exomonad/actor/src/resident_actor/retirement_controls_tests.rs',
        'exomonad/actor/src/resident_actor/checkpoint_shutdown_tests.rs',
        'exomonad/actor/src/resident_actor/forest_shutdown_tests.rs',
        'exomonad/actor/src/resident_actor/green_runtime_tests.rs',
        'exomonad/actor/src/resident_actor/green_tests.rs',
        'exomonad/actor/src/resident_actor/jev_form_runtime_tests.rs',
        'exomonad/actor/src/resident_actor/jev_form_runtime_tests/recording.rs',
        'exomonad/actor/src/resident_actor/jev_form_runtime_tests/composed.rs',
        'exomonad/actor/src/resident_actor/owned_workbench/model_tests.rs',
        'exomonad/actor/src/resident_actor/scope_runtime_tests.rs',
        'exomonad/actor/src/resident_tools/cancellation_history_tests.rs',
        'exomonad/actor/src/resident_workbench/activation_preview_tests.rs',
        'exomonad/actor/src/resident_workbench/declaration_receipt_tests.rs',
        'exomonad/actor/src/resident_workbench/explicit_effect_support_tests.rs',
        'exomonad/actor/src/resident_workbench/failure_diagnostic_tests.rs',
        'exomonad/actor/src/resident_workbench/tool_dispatch_tests.rs',
        'exomonad/actor/src/resident_workbench/display_callback_tests.rs',
    })),
    ('tidepool-runtime', frozenset({
        'tidepool/runtime/src/retained_core_receive_tests.rs',
        'tidepool/runtime/src/typed_receive_test_support.rs',
        'tidepool/runtime/src/session/activation_input_tests/compiler_end_history.rs',
        'tidepool/runtime/src/session/activation_input_tests/finite_source_world_history.rs',
        'tidepool/runtime/src/session/activation_input_tests/world_disposal_history.rs',
        'tidepool/runtime/src/session/world_cell_test_support.rs',
        'tidepool/runtime/src/session/world_cell_test_support/source_hidden_join.rs',
        'tidepool/runtime/src/session/resident_paired_publication_tests.rs',
        'tidepool/runtime/src/session/package_runtime_tests.rs',
        'tidepool/runtime/src/session/exact_recovery_acceptance_tests.rs',
        'tidepool/runtime/src/session/world_cell_test_support/publication_linearization.rs',
        'tidepool/runtime/src/session/world_cell_test_support/publication_semantic_currency.rs',
        'tidepool/runtime/src/session/registry_properties.rs',
        'tidepool/runtime/src/session/turn_finalization_tests.rs',
        'tidepool/runtime/src/session/turn_scaling_tests.rs',
        'tidepool/runtime/src/session/typed_segment_tests.rs',
        'tidepool/runtime/src/session/staged_world_acceptance_tests.rs',
        'tidepool/runtime/src/session/world_scaffold_diagnostic_tests.rs',
    })),
    ('tidepool-toolchain', frozenset({
        'tidepool/toolchain/src/artifact_inventory/compiler_projection_acquisition_tests.rs',
        'tidepool/toolchain/src/artifact_inventory/view_read_properties.rs',
        'tidepool/toolchain/src/artifacts/tests/exact_source_fixture.rs',
        'tidepool/toolchain/src/artifacts/tests/private_package_input_history.rs',
        'tidepool/toolchain/src/cache/source_manifest_properties.rs',
        'tidepool/toolchain/src/certified_products/home_self_issuer_tests.rs',
        'tidepool/toolchain/src/certified_products/planned_original_history_tests.rs',
        'tidepool/toolchain/src/certified_products/retained_core/properties.rs',
        'tidepool/toolchain/src/certified_products/tests/artifact_view_group_index_properties.rs',
        'tidepool/toolchain/src/certified_products/tests/complete_original_admission_properties.rs',
        'tidepool/toolchain/src/certified_products/tests/issued_interface_selection_history.rs',
        'tidepool/toolchain/src/certified_products/tests/native_request_history.rs',
        'tidepool/toolchain/src/certified_products/tests/publication_request_history.rs',
        'tidepool/toolchain/src/certified_products/tests/promotion_import_history.rs',
        'tidepool/toolchain/src/certified_products/tests/sparse_interface_selection_properties.rs',
        'tidepool/toolchain/src/declaration_context/native_availability_tests.rs',
        'tidepool/toolchain/src/declaration_context/type_import_properties.rs',
        'tidepool/toolchain/src/declaration_context/cold_exact_native_demand_tests.rs',
        'tidepool/toolchain/src/declaration_context/published_source/tests.rs',
        'tidepool/toolchain/src/declaration_context/published_source/history_properties.rs',
        'tidepool/toolchain/src/module_candidates/codec_measurement.rs',
        'tidepool/toolchain/src/module_candidates/fixture_packets.rs',
        'tidepool/toolchain/src/module_candidates/fixture_packets/codec.rs',
        'tidepool/toolchain/src/module_candidates/product_decode_observer.rs',
        'tidepool/toolchain/src/module_candidates/protected_native_availability_tests.rs',
        'tidepool/toolchain/src/module_candidates/tests/product_carry.rs',
        'tidepool/toolchain/src/artifact_inventory/package_occurrence_linkage_tests.rs',
        'tidepool/toolchain/src/artifacts/world_value_selection_tests.rs',
    })),
))

TEST_ONLY_FIXTURES = _ownership_table("fixtures", (
    ('exomonad-actor', frozenset({
        'exomonad/actor/src/request/fixtures/request-signature-progress.hs',
        'exomonad/actor/src/request/fixtures/watch-route.hs',
        'exomonad/actor/src/resident_actor/jev_recording_semantics.hs',
        'exomonad/actor/src/resident_actor/jev_form_runtime_tests/composed.hs',
        'exomonad/actor/src/request/fixtures/result-receiver.hs',
        'exomonad/actor/src/request/fixtures/result-request.hs',
        'exomonad/actor/src/fixtures/prepared-instance-agent-spec.hs',
        'exomonad/actor/src/fixtures/prepared-instance-provider.hs',
        'exomonad/actor/src/fixtures/request-alias-borrow.hs',
        'exomonad/actor/src/local_actor/failure_origin.hs',
        'exomonad/actor/src/resident_actor/capture_workspace_child.hs',
        'exomonad/actor/src/resident_actor/source_slots_inputs.hs',
        'exomonad/actor/src/resident_workbench/display_callback_immediate.hs',
    })),
    ('tidepool-extract-cmd', frozenset({
        'tidepool/extract-cmd/src/fixtures/build_products_worker.rs',
    })),
    ('exomonad-run-map', frozenset({
        'exomonad/run-map/src/fixtures/review-trace.jsonl',
    })),
    ('exomonad-host', frozenset({
        'exomonad/host/src/actor_host/embedded_checkpoint_capture.hs',
        'exomonad/host/src/actor_host/fixtures/harness_usecase_async.hs',
        'exomonad/host/src/actor_host/fixtures/harness_usecase_persona_accumulate_four.hs',
        'exomonad/host/src/actor_host/fixtures/harness_usecase_persona_accumulate_one.hs',
        'exomonad/host/src/actor_host/fixtures/harness_usecase_persona_accumulate_three.hs',
        'exomonad/host/src/actor_host/fixtures/harness_usecase_persona_accumulate_two.hs',
        'exomonad/host/src/actor_host/fixtures/harness_usecase_persona_display.hs',
        'exomonad/host/src/actor_host/fixtures/harness_usecase_persona_edit.hs',
        'exomonad/host/src/actor_host/fixtures/harness_usecase_persona_read.hs',
        'exomonad/host/src/actor_host/fixtures/harness_usecase_persona_readback.hs',
        'exomonad/host/src/actor_host/fixtures/harness_usecase_persona_setup.hs',
        'exomonad/host/src/actor_host/fixtures/harness_usecase_publish.hs',
        'exomonad/host/src/actor_host/fixtures/recipe_assertion_coverage.hs',
        'exomonad/host/src/actor_host/fixtures/recipe_fresh_original_epoch.hs',
        'exomonad/host/src/actor_host/fixtures/recipe_non_notebook_spec.hs',
        'exomonad/host/src/actor_host/fixtures/scripted_three_actor_capture.hs',
        'exomonad/host/src/actor_host/fixtures/scripted_three_actor_cleanup.hs',
        'exomonad/host/src/actor_host/fixtures/scripted_three_actor_read.hs',
        'exomonad/host/src/actor_host/fixtures/scripted_three_actor_setup.hs',
        'exomonad/host/src/actor_host/fixtures/three_actor_workload_roster.json',
        'exomonad/host/src/actor_host/fixtures/ordinary_demand_probe.hs',
        'exomonad/host/src/actor_host/fixtures/ordinary_history_binding.hs',
        'exomonad/host/src/actor_host/fixtures/ordinary_history_declaration.hs',
        'exomonad/host/src/actor_host/fixtures/ordinary_history_empty_import.hs',
        'exomonad/host/src/actor_host/fixtures/ordinary_history_later_use.hs',
        'exomonad/host/src/actor_host/fixtures/ordinary_history_mixed.hs',
        'exomonad/host/src/actor_host/fixtures/ordinary_history_retained.hs',
        'exomonad/host/src/actor_host/fixtures/deepseek_offline_spawn.hs',
        'exomonad/host/src/actor_host/fixtures/deepseek_offline_join.hs',
        'exomonad/host/src/actor_host/fixtures/deepseek_offline_cleanup.hs',
        'exomonad/host/src/actor_host/fixtures/deepseek_offline_command_proof.hs',
        'exomonad/host/src/actor_host/fixtures/deepseek_offline_initial_score.rs',
        'exomonad/host/src/actor_host/fixtures/deepseek_offline_repaired_score.rs',
        'exomonad/host/src/actor_host/fixtures/deepseek_offline_score_tests.rs',
        'exomonad/host/src/actor_host/fixtures/saved-account-test.json',
        'exomonad/host/src/actor_host/fixtures/jev-recording-reload.hs',
        'exomonad/host/src/actor_host/fixtures/startup_persona_refresh.hs',
        'exomonad/host/src/actor_host/fixtures/startup_persona_web_selection.hs',
        'exomonad/host/src/actor_host/fixtures/coherent_reload_after_rejection.hs',
        'exomonad/host/src/actor_host/fixtures/coherent_reload_bind_a.hs',
        'exomonad/host/src/actor_host/fixtures/coherent_reload_late_a.hs',
        'exomonad/host/src/actor_host/fixtures/coherent_reload_noop.hs',
        'exomonad/host/src/actor_host/fixtures/coherent_reload_prompt_b.md',
        'exomonad/host/src/actor_host/fixtures/coherent_reload_publish_b.hs',
        'exomonad/host/src/actor_host/fixtures/jev_recording_publish.hs',
        'exomonad/host/src/actor_host/fixtures/reload_added_vibe.hs',
        'exomonad/host/src/actor_host/fixtures/reload_changed_work.hs',
        'exomonad/host/src/actor_host/fixtures/coherent_reload_reject.hs',
        'exomonad/host/src/actor_host/fixtures/coherent_reload_use_b.hs',
        'exomonad/host/src/actor_host/fixtures/coherent_reload_work_a.hs',
        'exomonad/host/src/actor_host/fixtures/coherent_reload_work_b.hs',
        'exomonad/host/src/actor_host/fixtures/coherent_reload_work_invalid.hs',
        'exomonad/host/src/actor_host/fixtures/startup_persona_refuse_native.hs',
        'exomonad/host/src/actor_host/fixtures/startup_context_spec.hs',
        'exomonad/host/src/actor_host/fixtures/startup_context_refresh.hs',
        'exomonad/host/src/actor_host/fixtures/startup_context_refresh_again.hs',
        'exomonad/host/src/actor_host/fixtures/startup_context_refresh_failure.hs',
        'exomonad/host/src/actor_host/fixtures/startup_children_spawn.hs',
        'exomonad/host/src/actor_host/fixtures/startup_child_activate.hs',
        'exomonad/host/src/actor_host/fixtures/startup_child_reply.hs',
        'exomonad/host/src/actor_host/cargo_report_contract.hs',
        'exomonad/host/src/actor_host/fresh_callable_result_setup.hs',
        'exomonad/host/src/actor_host/fresh_callable_result_read.hs',
        'exomonad/host/src/actor_host/fresh_callable_result_release.hs',
        'exomonad/host/src/actor_host/fresh_callable_exit_setup.hs',
        'exomonad/host/src/actor_host/fresh_callable_exit_read.hs',
        'exomonad/host/src/actor_host/fresh_result_source_actor.hs',
        'exomonad/host/src/actor_host/fresh_inherited_response_observer.hs',
        'exomonad/host/src/actor_host/command_tool_facts_gate.hs',
        'exomonad/host/src/actor_host/embedded_captured_child_reuse_nominal.hs',
        'exomonad/host/src/actor_host/fixtures/browser_agent_spec.hs',
        'exomonad/host/src/actor_host/fixtures/m3_fresh_default_cleanup.hs',
        'exomonad/host/src/actor_host/fixtures/m3_fresh_default_request.hs',
        'exomonad/host/src/actor_host/fixtures/m3_recursive_child.hs',
        'exomonad/host/src/actor_host/fixtures/m3_recursive_child_reply.hs',
        'exomonad/host/src/actor_host/fixtures/m3_recursive_cleanup.hs',
        'exomonad/host/src/actor_host/fixtures/m3_recursive_grandchild_refusal.hs',
        'exomonad/host/src/actor_host/fixtures/m3_recursive_grandchild_reply.hs',
        'exomonad/host/src/actor_host/fixtures/m3_recursive_root.hs',
        'exomonad/host/src/actor_host/fixtures/m3_recursive_setup.hs',
        'exomonad/host/src/actor_host/fixtures/request_reload_agent_spec.hs',
        'exomonad/host/src/actor_host/fixtures/retained_handler_agent_spec.hs',
        'exomonad/host/src/actor_host/fixtures/retained_handler_tools.hs',
        'exomonad/host/src/actor_host/fixtures/shared_worker_cleanup.hs',
        'exomonad/host/src/actor_host/fixtures/shared_worker_forget.hs',
        'exomonad/host/src/actor_host/fixtures/shared_worker_forward.hs',
        'exomonad/host/src/actor_host/fixtures/shared_worker_setup.hs',
        'exomonad/host/src/actor_host/fixtures/shared_worker_survivor.hs',
        'exomonad/host/src/actor_host/fixtures/unconstrained_spec_later_helper.hs',
        'exomonad/host/src/actor_host/m1_cancel_cell.hs',
        'exomonad/host/src/actor_host/m1_distinct_actor_workloads.json',
        'exomonad/host/src/actor_host/m1_eight_actor_launch.hs',
        'exomonad/host/src/actor_host/m1_warm_cell_workloads.json',
        'exomonad/host/src/actor_host/notebook_explicit_display_budget_failure.hs',
        'exomonad/host/src/actor_host/notebook_explicit_display_siblings.hs',
        'exomonad/host/src/actor_host/notebook_explicit_display_untrusted_callback.hs',
        'exomonad/host/src/actor_host/notebook_prefix_baseline.hs',
        'exomonad/host/src/actor_host/notebook_prefix_failure.hs',
        'exomonad/host/src/actor_host/prepared_display_failure.hs',
        'exomonad/host/src/actor_host/prepared_display_success.hs',
        'exomonad/host/src/actor_host/prepared_runtime_children.hs',
        'exomonad/host/src/actor_host/prepared_runtime_spec.hs',
        'exomonad/host/src/actor_host/recipe_checks/prepared_contract_expression.hs',
        'exomonad/host/src/actor_host/restart_effect_once.hs',
    })),
    ('tidepool-runtime', frozenset({
        'tidepool/runtime/tests/fixtures/PackageCafIsolation.hs',
        'tidepool/runtime/tests/fixtures/WorldPackageRuntime.hs',
        'tidepool/runtime/tests/fixtures/RetainedReceiveOwner.hs',
        'tidepool/runtime/tests/fixtures/RetainedReceiveSupport.hs',
        'tidepool/runtime/tests/fixtures/RetainedReceiveProbe.hs',
        'tidepool/runtime/tests/fixtures/RetainedReceiveConsumer.hs',
        'tidepool/runtime/src/session/fixtures/activation-input-request-layout.hs',
        'tidepool/runtime/src/session/fixtures/ProvenanceSharedRequest.hs',
        'tidepool/runtime/src/session/fixtures/world-native-captured-home.hs',
        'tidepool/runtime/src/session/fixtures/world-scaffold-prior.hs',
        'tidepool/runtime/src/session/fixtures/world-scaffold-record-partial.hs',
        'tidepool/runtime/src/session/fixtures/world-scaffold-record-complete.hs',
        'tidepool/runtime/src/session/fixtures/activation-preview-retained-prefix.hs',
        'tidepool/runtime/src/session/fixtures/activation-preview-retained-request.hs',
        'tidepool/runtime/src/session/fixtures/checked-home-relay.hs',
        'tidepool/runtime/src/session/fixtures/checked-home-value.hs',
        'tidepool/runtime/src/session/fixtures/checked-interface-publication.hs',
        'tidepool/runtime/src/session/fixtures/checked-interleaved-declaration.hs',
        'tidepool/runtime/src/session/fixtures/checked-local-declaration.hs',
        'tidepool/runtime/src/session/fixtures/checked-native-support.hs',
        'tidepool/runtime/src/session/fixtures/checked-same-stage-native-capture.hs',
        'tidepool/runtime/src/session/fixtures/checked-search-invalid.hs',
        'tidepool/runtime/src/session/fixtures/checked-search-original.hs',
        'tidepool/runtime/src/session/fixtures/checked-tiny-support.hs',
        'tidepool/runtime/src/session/fixtures/compiled-cell-independent-original.hs',
        'tidepool/runtime/src/session/fixtures/compiled-cell-local-fixity.hs',
        'tidepool/runtime/src/session/fixtures/compiled-cell-mixed-original.hs',
        'tidepool/runtime/src/session/fixtures/compiled-cell-native-binding-declaration.hs',
        'tidepool/runtime/src/session/fixtures/compiled-cell-native-binding-support.hs',
        'tidepool/runtime/src/session/fixtures/compiled-cell-record-selector.hs',
        'tidepool/runtime/src/session/fixtures/compiled-cell-simple.hs',
        'tidepool/runtime/src/session/fixtures/compiled-cell-source-selected-declaration.hs',
        'tidepool/runtime/src/session/fixtures/constraint-tuple-G1.hs',
        'tidepool/runtime/src/session/fixtures/exact-join-original.hs',
        'tidepool/runtime/src/session/fixtures/owned-result-callable.hs',
        'tidepool/runtime/src/session/fixtures/owned-result-receiver.hs',
        'tidepool/runtime/src/session/fixtures/paired-instance-only.hs',
        'tidepool/runtime/src/session/fixtures/paired-late-operator.hs',
        'tidepool/runtime/src/session/fixtures/paired-public-value-only.hs',
        'tidepool/runtime/src/session/fixtures/paired-rebase-A.hs',
        'tidepool/runtime/src/session/fixtures/paired-rebase-B.hs',
        'tidepool/runtime/src/session/fixtures/paired-rich-A1.hs',
        'tidepool/runtime/src/session/fixtures/paired-rich-A2.hs',
        'tidepool/runtime/src/session/fixtures/paired-rich-B.hs',
        'tidepool/runtime/src/session/fixtures/paired-rich-base.hs',
        'tidepool/runtime/src/session/fixtures/protected-scale-bind.hs',
        'tidepool/runtime/src/session/fixtures/protected-scale-foundation.hs',
        'tidepool/runtime/src/session/fixtures/provenance-shared-request-producer.hs',
        'tidepool/runtime/src/session/fixtures/provenance-shared-request-receiver.hs',
        'tidepool/runtime/src/session/fixtures/recovery-control.hs',
        'tidepool/runtime/src/session/fixtures/recovery-dependent.hs',
        'tidepool/runtime/src/session/fixtures/recovery-live-bind.hs',
        'tidepool/runtime/src/session/fixtures/recovery-live-declaration.hs',
        'tidepool/runtime/src/session/fixtures/recovery-original.hs',
        'tidepool/runtime/src/session/fixtures/resident-receive-value-runner.hs',
        'tidepool/runtime/src/session/fixtures/resident-receive-value.hs',
        'tidepool/runtime/src/session/fixtures/retained-import-consumer.hs',
        'tidepool/runtime/src/session/fixtures/retained-import-producer.hs',
        'tidepool/runtime/src/session/fixtures/retained-import-replacement.hs',
        'tidepool/runtime/src/session/fixtures/typed-segment-illtyped.hs',
        'tidepool/runtime/src/session/fixtures/typed-segment-let-generalization.hs',
        'tidepool/runtime/src/session/fixtures/typed-segment-oracle.hs',
        'tidepool/runtime/src/session/fixtures/typed-segment-probe-support.hs',
        'tidepool/runtime/src/session/fixtures/staged-world-first-demands.hs',
        'tidepool/runtime/src/session/fixtures/typed-segment-retained-bottom.hs',
        'tidepool/runtime/src/session/fixtures/typed-segment-strict-publication.hs',
        'tidepool/runtime/src/session/fixtures/unrelated-home-value.hs',
    })),
    ('tidepool-toolchain', frozenset({
        'tidepool/toolchain/tests/fixtures/sealed-publication/PublicationHelper.hs',
        'tidepool/toolchain/tests/fixtures/sealed-publication/PublicationTarget.hs',
        'tidepool/toolchain/tests/fixtures/sealed-publication/SourceOriginalSupport.hs',
        'bridge/haskell/test-prepared-stg/ModuleProductA.hs',
        'bridge/haskell/test-prepared-stg/ModuleProductB.hs',
        'tidepool/toolchain/src/fixtures/pure_command_projection_diagnostics.json',
        'tidepool/toolchain/tests/fixtures/deployment-module-package/Consumer.hs',
        'tidepool/toolchain/tests/fixtures/home-self-issuer/HomeSelf.hs',
        'tidepool/toolchain/tests/fixtures/home-self-issuer/HomeSelfCapture.hs',
        'tidepool/toolchain/tests/fixtures/invocation-output/NativeTargets.hs',
        'tidepool/toolchain/tests/fixtures/materialization-fault.c',
        'tidepool/toolchain/tests/fixtures/owned-declaration/ExactConsumer.hs',
        'tidepool/toolchain/tests/fixtures/owned-declaration/G1.hs',
        'tidepool/toolchain/tests/fixtures/owned-declaration/G3.hs',
        'tidepool/toolchain/tests/fixtures/typeable-tuple/G1.hs',
        'tidepool/toolchain/tests/fixtures/world-native/CellTemplate.hs',
        'tidepool/toolchain/tests/fixtures/package-occurrence-linkage/DuplicateEnvelope.hs',
        'tidepool/toolchain/tests/fixtures/package-occurrence-linkage/MultiOrdinalHome.hs',
        'tidepool/toolchain/tests/fixtures/package-occurrence-linkage/MultiOrdinalHomeConsumer.hs',
        'tidepool/toolchain/tests/fixtures/package-occurrence-linkage/RepeatedSlots.hs',
        'tidepool/toolchain/tests/fixtures/package-occurrence-linkage/SameDirectDifferentChildren.hs',
        'tidepool/toolchain/tests/fixtures/package-occurrence-linkage/SameSealTwoProducts.hs',
        'tidepool/toolchain/tests/fixtures/package-occurrence-linkage/TransitiveCompetitor.hs',
        'tidepool/toolchain/tests/fixtures/package-occurrence-linkage/TransitiveHomeLeaf.hs',
        'tidepool/toolchain/tests/fixtures/package-occurrence-linkage/TransitiveHomeMiddle.hs',
        'tidepool/toolchain/tests/fixtures/package-occurrence-linkage/TransitiveHomeTarget.hs',
        'tidepool/toolchain/tests/fixtures/package-occurrence-linkage/historical/1f79dd87206bbc08214753a81c95640716af7fe4a5f37e6136e34fd511791831.cbor',
        'tidepool/toolchain/tests/fixtures/package-occurrence-linkage/historical/60ce18cc7d6597a7c9d722cd3f67e6a075dd2cb18b9527df3a92291f004198ef.cbor',
        'tidepool/toolchain/tests/fixtures/package-occurrence-linkage/historical/b368ec8ef4902789555bb86f675776e6e87a41f24bcb6a65ba33147996227f8e.cbor',
        'tidepool/toolchain/tests/fixtures/package-occurrence-linkage/historical/ee13b574bd96c502c120c40e4f781135b70fa403435bf6523fd47c75c071e834.cbor',
        'tidepool/toolchain/tests/fixtures/package-occurrence-linkage/historical/interfaces/6988c13c50a8825f7e213169335c36794420f32e3b91b02595c54b7712811e5d.hi',
        'tidepool/toolchain/tests/fixtures/package-occurrence-linkage/historical/interfaces/f92f4bca26b2258dfb7c495018b614a4efc334cfad6fcf15c2d2179d12cb137a.hi',
        'tidepool/toolchain/tests/fixtures/package-occurrence-linkage/historical/manifest.json',
        'tidepool/toolchain/tests/fixtures/world-native/CachedPackageWorldHome.hs',
        'tidepool/toolchain/tests/fixtures/world-native/CachedPackageWorldItem.hs',
        'tidepool/toolchain/tests/fixtures/world-native/PackageCellTemplate.hs',
        'tidepool/toolchain/tests/fixtures/world-native/PackageWorldConsumer.hs',
        'tidepool/toolchain/tests/fixtures/world-native/PackageWorldItem.hs',
    })),
))

# A fixture can contain Rust text without being a parsed module. Keep the roles
# reviewed explicitly; compiler dep-info does not identify that distinction.
TEST_ONLY_SOURCES = {
    package: modules | TEST_ONLY_FIXTURES.get(package, frozenset())
    for package, modules in TEST_ONLY_MODULES.items()
}


def integration_target_sources(targets):
    return target_module_sources(target for target in targets if "test" in target.get("kind", []))


def target_module_sources(targets, *, include_tests=True):
    """Map Rust modules reachable from crate roots to their owning targets.

    Unknown module declarations are reported separately so selectors can widen
    their obligation. Only an unconditional cfg(test) excludes a module from
    the production walk. Keep both sides of feature and platform choices.
    """
    from pathlib import Path

    path_attr = re.compile(r'#\[path\s*=\s*"([^"]+)"\]')
    test_attr = re.compile(r'#\[cfg\s*\(\s*test\s*\)\s*\]')
    module = re.compile(r'(?m)(?:(?P<line_start>^)|(?<=;))[ \t]*(?P<attrs>(?:#\[[^\]\n]*\][ \t]*)*)'
                        r'(?:pub(?:\([^)]*\))?\s+)?mod\s+(?P<name>\w+)\s*;')
    result = {}
    unknown = set()

    for target in targets:
        entry = Path(target["src_path"]).resolve()
        pending = [entry]
        seen = set()
        while pending:
            source = pending.pop()
            if source in seen:
                continue
            seen.add(source)
            target_name = target.get("name", Path(target["src_path"]).stem)
            result.setdefault(source, set()).add(target_name)
            try:
                text = source.read_text(encoding="utf-8")
            except (OSError, UnicodeDecodeError):
                unknown.add(target_name)
                continue
            source_lines = text.splitlines()
            for match in module.finditer(text):
                line_index = text.count("\n", 0, match.start())
                attrs = [match["attrs"]]
                # A preceding declaration on this line owns any earlier attributes.
                cursor = line_index - 1 if match["line_start"] is not None else -1
                while cursor >= 0:
                    line = source_lines[cursor].strip()
                    if re.fullmatch(r'(?:#\[[^\]]*\]\s*)+(?://.*)?', line):
                        attrs.append(line.partition("//")[0])
                    elif line and not line.startswith(("//", "/*", "*", "*/")):
                        break
                    cursor -= 1
                if not include_tests and any(test_attr.search(line) for line in attrs):
                    continue
                attr = [value for line in reversed(attrs) for value in path_attr.finditer(line)]
                if attr:
                    child = (source.parent / attr[-1][1]).resolve()
                else:
                    name = match["name"]
                    base = source.parent if source == entry or source.name in ("mod.rs", "lib.rs", "main.rs") else source.parent / source.stem
                    options = (base / f"{name}.rs", base / name / "mod.rs")
                    existing = [item.resolve() for item in options if item.is_file()]
                    if len(existing) != 1:
                        unknown.add(target_name)
                        continue
                    child = existing[0]
                if not child.is_file():
                    unknown.add(target_name)
                else:
                    pending.append(child)
    return result, unknown


def registration_errors(metadata, root):
    """Report missing suite roots, unresolved modules, and orphan test files."""
    from pathlib import Path
    errors = []
    members = set(metadata["workspace_members"])
    for package in metadata["packages"]:
        if package["id"] not in members:
            continue
        for source in sorted(TEST_ONLY_SOURCES.get(package["name"], ())):
            if not (Path(root) / source).is_file():
                errors.append(f"{package['name']}: registered test-only source is missing: {source}")
        package_root = Path(package["manifest_path"]).parent
        tests = package_root / "tests"
        if not (tests / "suites").is_dir():
            continue
        targets = package["targets"]
        graph, unknown = integration_target_sources(targets)
        root_counts = {}
        for target in targets:
            if "test" in target.get("kind", []):
                path = Path(target["src_path"]).resolve()
                root_counts[path] = root_counts.get(path, 0) + 1
        suite_roots = {p.resolve() for p in (tests / "suites").glob("*.rs")}
        for suite_root in suite_roots:
            if root_counts.get(suite_root, 0) != 1:
                errors.append(f"{package['name']}: suite entry point is not registered: {suite_root.name}")
        for target in sorted(unknown):
            errors.append(f"{package['name']}: cannot resolve every module for target {target}")
        test_attribute = re.compile(r"#\[(?:tokio::)?test\b|#\[test_case\b|#\[rstest\b")
        for source in sorted(tests.rglob("*.rs")):
            try:
                text = source.read_text(encoding="utf-8")
            except (OSError, UnicodeDecodeError):
                continue
            if not test_attribute.search(text):
                continue
            owners = graph.get(source.resolve(), set())
            if not owners:
                errors.append(f"{package['name']}: test source is not registered: {source.relative_to(tests)}")
    return errors


def test_source_owner(path):
    """Return the owning package for an explicitly registered test-only path."""
    return next((package for package, sources in TEST_ONLY_SOURCES.items()
                 if path in sources), None)
