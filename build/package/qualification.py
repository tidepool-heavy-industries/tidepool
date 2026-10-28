#!/usr/bin/env python3
"""Freeze and qualify one native Exomonad deployment at its final path."""
from __future__ import annotations

import argparse
import atexit
import ctypes
import errno
from contextlib import contextmanager
from enum import Enum
import hashlib
import importlib.util
import json
import os
from pathlib import Path
from pathlib import PurePosixPath
import re
import shutil
import shlex
import signal
import stat
import struct
import subprocess
import sys
import tempfile
import time
import tomllib
from typing import NamedTuple

M2_SURVIVAL_TEST = "actor_host::embedded_captured_unfold_tests::embedded_captured_children_and_capture_survive_failure_of_the_unfinished_parent_cell"
M2_NOMINAL_JOIN_TEST = "actor_host::embedded_captured_unfold_tests::embedded_same_root_parked_nominal_a_joins_later_b_publication"
M2_CHECKPOINT_RELEASE_TEST = "actor_host::embedded_checkpoint_release_tests::released_checkpoint_keeps_an_admitted_childs_hosted_context"
M2_SELECTED_CODING_TEST = "actor_host::fresh_child_tests::scaffolded_selected_coding_child_preserves_workspace_input_and_effect_row"
M2_SHUTDOWN_TEST = "actor_host::embedded_captured_unfold_tests::embedded_host_shutdown_after_child_failure_settles_active_calls"
M2_COORDINATOR_TEST = "actor_host::embedded_captured_unfold_tests::embedded_coordinator_failure_after_child_failure_preserves_cleanup_proof"
M2_TESTS = [
    "actor_host::embedded_captured_unfold_tests::admitted_cell_late_type_error_has_no_effect_or_publication_on_retry",
    "actor_host::embedded_captured_unfold_tests::embedded_captured_unfold_awaits_two_child_replies_before_parent_call_returns",
    M2_SURVIVAL_TEST,
    M2_NOMINAL_JOIN_TEST,
    "actor_host::embedded_captured_unfold_tests::embedded_parked_captured_pipeline_cancellation_settles_invocation_owned_children",
    M2_CHECKPOINT_RELEASE_TEST,
    M2_SELECTED_CODING_TEST,
    M2_SHUTDOWN_TEST,
    M2_COORDINATOR_TEST,
]
UNIFIED_REGRESSION_TESTS = [
    "actor_host::documentation_tests::published_reflect_example_preserves_boundary_results",
    "actor_host::documentation_tests::published_human_form_example_handles_unbound_host",
    "actor_host::embedded_policy::operation_settlement_tests::schema_argument_and_selected_tool_refusals_acknowledge_only_issued_operations",
    "actor_host::embedded_policy::operation_settlement_tests::sealed_and_retired_mailboxes_keep_no_admission_acknowledgement",
    "actor_host::embedded_policy::operation_settlement_tests::acknowledged_schema_refusal_then_native_close_cancels_only_the_successor_request",
]
SPECIALIST_ACCEPTANCE_TESTS = [
    "actor_host::researcher_acceptance_tests::source_backed_web_researcher_settles_two_typed_requests",
    "actor_host::researcher_acceptance_tests::dedicated_web_researcher_uses_the_same_injected_transport",
    "actor_host::researcher_acceptance_tests::source_backed_reply_refuses_invalid_and_queued_domain_then_settles_once",
    "actor_host::persona_file_tools_acceptance_tests::installed_file_tools_repair_a_draft_after_notebook_refusal_without_compilation",
]
M1_TESTS = ["actor_host::m1_host_tests::production_browser_executes_resident_haskell_retries_and_controls_root"]
MODEL_CALL_POLICY_TESTS = [
    "actor_host::cell_model::tests::typed_cell_model_selection_checks_actor_grants_before_provider_work",
]
PERSONA_RELEASE_CONTRACT_TESTS = [
    "actor_host::operation_observation::tests::native_status_and_authenticated_gui_observe_the_same_operation_while_notebook_is_busy",
    "actor_host::source_reload_tests::reloaded_choice_retains_a_file_read_continuation_across_cells",
]
RESPONSE_CONTINUATION_TESTS = [
    "actor_host::embedded_service::restart_tests::driver_reopens_retained_final_without_provider_then_waits_for_explicit_input",
    "actor_host::embedded_service::restart_tests::driver_retains_actor_after_eof_and_explicit_recovery_never_redispatches_admitted_call",
    "actor_host::embedded_service::restart_tests::blocked_actor_can_be_retired_through_its_browser_owner_without_inference",
]
OUTER_RESTART_TESTS = [
    "exomonad::production_restart_acceptance_tests::outer_host_stop_and_crash_restore_accepted_source_and_selected_account_without_replay",
    "exomonad::production_restart_acceptance_tests::outer_host_rolls_split_binding_admission_forward_and_refuses_missing_issued_evidence",
    "exomonad::production_restart_acceptance_tests::outer_host_before_launch_admission_is_nonrunnable_without_allocating_an_epoch",
    "exomonad::production_restart_acceptance_tests::outer_host_uncertain_initializer_refuses_before_successor_without_replaying_effects",
    "exomonad::production_restart_acceptance_tests::outer_host_pending_effect_after_crash_remains_blocked_without_replay",
]
PERSONA_STARTUP_TESTS = [
    "actor_host::startup_persona_acceptance_tests::actual_persona_arrives_refreshes_and_retires_without_judgment",
    "actor_host::startup_persona_acceptance_tests::persona_web_selection_retains_native_judgment_and_empty_control",
    "actor_host::startup_persona_acceptance_tests::persona_with_shared_workspace_keeps_effects_and_later_cells_usable",
    "actor_host::embedded_recovery_tests::production_persona_crash_preserves_edited_context_without_reinitialization",
    "actor_host::coherent_reload_acceptance_tests::coherent_reload_replaces_the_notebook_and_prompts_without_rewriting_issued_work",
    "actor_host::embedded_recovery_tests::production_coherent_reload_recovers_published_configuration_without_recapturing_draft",
    "actor_host::embedded_recovery_tests::production_coherent_reload_recovery_refuses_corrupt_selected_installer",
    "actor_host::coherent_reload_acceptance_tests::standard_reload_retains_complete_large_source_receipts_after_publication",
    "actor_host::coherent_reload_acceptance_tests::reload_rejects_staged_binding_without_trailing_units",
    "actor_host::coherent_reload_acceptance_tests::reload_rejects_staged_declaration_without_trailing_units",
    "actor_host::coherent_reload_acceptance_tests::reload_rejects_bound_result_without_trailing_units",
    "actor_host::coherent_reload_acceptance_tests::bindingless_reload_rejects_trailing_effects_without_replaying_reload",
    "actor_host::startup_context_acceptance_tests::released_root_startup_already_owns_its_source_generation",
]
HARNESS_PERFORMANCE_TESTS = [
    "actor_host::context_transaction_acceptance_tests::harness_usecase_performance::production_harness_notebook_usecase_phases",
]
HARNESS_THREE_ACTOR_PERFORMANCE_TESTS = [
    "actor_host::scripted_three_actor_performance::production_harness_three_actor_capture_phases",
]
M3_RECURSIVE_TESTS = [
    "actor_host::scripted_recursive_acceptance::production_harness_recursive_captured_helper_and_typed_replies",
    "actor_host::scripted_recursive_acceptance::production_harness_fresh_default_workspace_shell_and_typed_text_reply",
    "actor_host::embedded_agent_spec_tests::accepted_reply_resumes_after_parked_notebook_and_provider_completion",
]
RESULT_DELIVERY_CASES = {
    "actor_host::fresh_child_tests::fresh_context_child_owns_and_retires_its_machine": {
        "placement": "distinct child and issuer sessions",
        "input_path": "FreshCtx request with parent-declared nominal input",
        "force_after_child_gone": [42],
    },
    "actor_host::fresh_child_tests::fresh_context_callable_reply_survives_retirement_and_request_forget": {
        "placement": "distinct child and issuer sessions",
        "input_path": "FreshCtx typed request with integer input 41",
        "force_after_child_gone": [42, 42, 51, 42, 39],
        "repeated_read": "await response followed by pollResponse",
        "receipt_equality": ["execution", "worktree"],
        "watch_after_request_and_watch_forget": [42, 141, 42, 31],
        "stale_request_refused": True,
    },
    "actor_host::fresh_child_tests::fresh_context_inherited_response_preserves_value_and_watch_custody": {
        "placement": "issuer, producer and observer have distinct sessions",
        "input_path": "pending Request supplied as genuine FreshCtx observer input",
        "force_after_child_gone": "saved scalar and callable projections after producer retirement",
        "cleanup_owner_transfer": True,
        "returned_pending_handle": True,
        "watch_forget": True,
        "receipt_equality": ["execution", "worktree"],
    },
    "actor_host::custody_tests::inherited_response_late_fill_and_release_preserve_extracted_value": {
        "placement": "issuer, producer and captured observer share one actual session",
        "input_path": "captured pending Request; same custody history as dedicated control",
        "force_after_child_retirement": "saved scalar and callable projections",
        "cleanup_owner_transfer": True,
        "returned_pending_handle": True,
        "watch_forget": True,
        "receipt_equality": ["execution", "worktree"],
    },
    "actor_host::fresh_child_tests::fresh_context_typed_exit_and_replacement_retain_callable_value": {
        "placement": "issuer, typed predecessor and replacement have distinct sessions",
        "input_path": "Selected empty effect row typed actor with scalar and callable state",
        "predecessor_cancelled": True,
        "force_after_child_gone": [41, 42, 51, 41, 39],
        "repeated_read": "awaitExit followed by pollExit",
    },
    "actor_host::fresh_child_tests::fresh_context_source_reads_actual_progress_and_result_before_typed_exit": {
        "placement": "captured producer shares issuer session; collector has a distinct session",
        "input_path": "real progressSource and settlementSource publications",
        "forced_source_values": [13, 30, -7, -1, 42],
        "force_after_child_gone": "collector typed exit state",
    },
}
HARNESS_PERFORMANCE_REPORTER = "scripts/harness-usecase-perf-report.py"
PREPARED_CHILD_TESTS = [
    "actor_host::prepared_runtime_acceptance::production_prepared_toolset_twenty_children_execute_original_native_probe",
    "actor_host::scaffold_admission_tests::prepared_scaffolded_agent_spec_and_context_fork_execute_originals",
]
DESCRIPTOR = "share/exomonad/qualification.json"
QUALIFICATION_SCHEMA = 5
PRODUCTION_ENTRY_SCHEMA = 4
BROWSER_DRIVER_ROOT = "share/exomonad/browser-driver"
BROWSER_DRIVER_TARGET = "//build/testing/browser:driver_bundle"
BROWSER_DRIVER_SOURCES = {
    "driver.mjs": "build/testing/browser/driver.mjs",
    "package.json": "nix/browser-test/package.json",
    "package-lock.json": "nix/browser-test/package-lock.json",
}
UNSET_ENVIRONMENT = (
    "TIDEPOOL_CACHE_DIR", "TIDEPOOL_COMPILE_CACHE_DIR", "TIDEPOOL_BUILD_PRODUCTS_DIR",
    "TIDEPOOL_EXTRACT_DAEMON_SOCKET", "TIDEPOOL_EXTRACT_REQUIRED_DAEMON_ENDPOINT", "TIDEPOOL_COMPILER_MODULES",
    "TIDEPOOL_EXTRACT_MEASUREMENT_DAEMON_PID", "TIDEPOOL_EXTRACT_MEASUREMENT_DAEMON_PRODUCER",
    "TIDEPOOL_EXTRACT_MEASUREMENT_DAEMON_EPOCH",
    "TIDEPOOL_COMPILER_DEPLOYMENT", "TIDEPOOL_COMPILER_SERVICE_SOURCE_CONFIG", "TIDEPOOL_COMPILER_SERVICE_SOURCE_CONFIG_SHA256",
    "TIDEPOOL_COMPILER_PACKAGE_PROFILE", "TIDEPOOL_COMPILER_PACKAGE_PROFILE_SHA256",
    "TIDEPOOL_COMPILER_SERVICE_EPOCH", "TIDEPOOL_COMPILER_PACKAGE_SOURCE_ID",
    "TIDEPOOL_COMPILER_PACKAGE_PROFILE_ID", "TIDEPOOL_COMPILER_WORKER_INSTANCE",
    "TIDEPOOL_EXTRACT_WORKER", "TIDEPOOL_PREPARED_ROOT_ENTRY", "TIDEPOOL_PREPARED_BUILTIN_ENTRIES",
    "TIDEPOOL_EXTRACT", "TIDEPOOL_PRELUDE_DIR", "TIDEPOOL_GHC_LIBDIR",
    "TIDEPOOL_TEST_SYSTEMD_RUN", "TIDEPOOL_TEST_SYSTEMCTL",
    "TIDEPOOL_TEST_FIXTURE_ROOT", "TIDEPOOL_RECIPE_WORKSPACE",
    "EXOMONAD_OFFLINE_RUSTC", "EXOMONAD_OFFLINE_CC",
    "EXOMONAD_EMBEDDED_ASSET_ROOT", "EXOMONAD_WORKSPACE_GITLINK", "EXOMONAD_WORKSPACE_GIT_BUNDLE", "EXOMONAD_NIX_BIN", "EXOMONAD_NIX_OFFLINE", "LD_LIBRARY_PATH", "LD_PRELOAD", "LD_AUDIT", "TIDEPOOL_EXTRACT_NO_DAEMON",
)
ARTIFACT_TARGETS = {
    "bin/exomonad-unwrapped": "//exomonad/host:exomonad",
    "bin/exomonad-view-helper": "//exomonad/host:exomonad-view-helper",
    "bin/tidepool-extract": "//tidepool/extract-cmd:tidepool-extract",
    "bin/tidepool-extract-bin": "//bridge/haskell:tidepool_extract_bin",
    "bin/tidepool-tests": "//exomonad/host:exomonad_host_unit_tests",
}
OFFLINE_COMPILERS = ("EXOMONAD_OFFLINE_RUSTC", "EXOMONAD_OFFLINE_CC")
EXTERNAL_INPUTS = {*OFFLINE_COMPILERS, "TIDEPOOL_GHC_LIBDIR", "TIDEPOOL_BROWSER_NODE", "PLAYWRIGHT_BROWSERS_PATH", "runtime_tools"}
BUILD_CONTRACT_FIELDS = ("profile", "feature_profile", "stdlib_mode", "startup_mode", "source_inputs", "source_inputs_sha256", "artifacts", "browser_driver", "recipe_workspace", "offline_compilers")
CATALOG_SOURCE_METADATA = "catalog-sources.json"
CATALOG_SOURCE_ROOTS = {"effects": "effects", "stdlib": "lib", "actors": "actors", "jev": "jev/core"}
RETAINED_CATALOG_SOURCES = "share/exomonad/retained-catalog-sources.json"
NATIVE_CATALOG_BUILD = "native-catalog-build.json"
NATIVE_ROOT_ENTRY_BUILD = "native-root-entry-build.json"
NATIVE_SOURCE_ROLES = ["stable_effects", "stdlib", "actors", "jev"]
ROOT_ENTRY_SOURCE = "TidepoolPreparedDriver.hs"
ROOT_ENTRY_SOURCE_OWNER = "//tidepool/runtime:tidepool-entry-source"
ROOT_ENTRY_GENERATOR_SOURCE = "tidepool/runtime/src/bin/tidepool-entry-source.rs"
BUILTIN_ENTRY_SOURCES = {
    "workbench": ("TidepoolPreparedWorkbench.hs", "installDefaultWorkbench"),
    "async_workbench": ("TidepoolPreparedAsyncWorkbench.hs", "installDefaultAsyncWorkbench"),
}
CATALOG_TEST = "actor_host::packaged_catalog_tests::packaged_cohort_executes_and_displays_without_build_inputs"
REQUIRED_RUNTIME_EXECUTABLES = (
    "bash", "python3", "dirname", "git", "bwrap", "tmux", "systemd-run", "systemctl", "nix", "nix-store",
    "rg", "find", "sed",
)

def programs(root: Path) -> dict:
    return {"libtest": str(root / "bin/tidepool-tests"),
            "runner": str(root / "share/exomonad/isolated-libtest.py"),
            "harness_perf_reporter": str(root / "share/exomonad/harness-usecase-perf-report.py"),
            "host": str(root / "bin/exomonad"), "host_elf": str(root / "bin/exomonad-unwrapped")}

def cohorts() -> dict:
    return {"m2": {"tests": M2_TESTS, "expected_count": len(M2_TESTS), "ignored": False, "timeout": 600,
                   "compiler_mode": "owned-resident", "require_confirmed_cleanup": True,
                   "case_timeouts": {M2_SURVIVAL_TEST: 900, M2_NOMINAL_JOIN_TEST: 900,
                                     M2_CHECKPOINT_RELEASE_TEST: 900,
                                     M2_SELECTED_CODING_TEST: 900}},
            "persona-specialists": {
                "tests": SPECIALIST_ACCEPTANCE_TESTS, "expected_count": len(SPECIALIST_ACCEPTANCE_TESTS),
                "ignored": False, "timeout": 900, "compiler_mode": "owned-resident",
                "max_jobs": 1, "retain_artifacts": True, "require_confirmed_cleanup": True,
                "required_stdlib_mode": "catalog-backed", "required_startup_mode": "prepared",
                "required_environment": ["TIDEPOOL_COMPILER_MODULES", "TIDEPOOL_PREPARED_ROOT_ENTRY",
                                         "EXOMONAD_EMBEDDED_ASSET_ROOT", "TIDEPOOL_TEST_FIXTURE_ROOT"]},
            "unified-regressions": {"tests": UNIFIED_REGRESSION_TESTS,
                                    "expected_count": len(UNIFIED_REGRESSION_TESTS),
                                    "ignored": False, "timeout": 600,
                                    "compiler_mode": "owned-resident", "require_confirmed_cleanup": True},
            "m1": {"tests": M1_TESTS, "expected_count": 1, "ignored": True, "timeout": 900,
                   "compiler_mode": "owned-resident", "require_confirmed_cleanup": True},
            "response-continuation": {
                "tests": RESPONSE_CONTINUATION_TESTS, "expected_count": len(RESPONSE_CONTINUATION_TESTS),
                "ignored": False, "timeout": 900, "compiler_mode": "owned-resident",
                "max_jobs": 2, "retain_artifacts": True, "require_confirmed_cleanup": True,
                "required_stdlib_mode": "catalog-backed", "required_startup_mode": "prepared",
                "required_environment": ["TIDEPOOL_COMPILER_MODULES", "TIDEPOOL_PREPARED_ROOT_ENTRY",
                                         "EXOMONAD_EMBEDDED_ASSET_ROOT", "TIDEPOOL_TEST_FIXTURE_ROOT"]},
            "outer-restart": {
                "tests": OUTER_RESTART_TESTS, "expected_count": len(OUTER_RESTART_TESTS),
                "ignored": True, "timeout": 1200, "compiler_mode": "owned-resident", "require_confirmed_cleanup": True,
                "max_jobs": 2, "retain_artifacts": True,
                "required_stdlib_mode": "catalog-backed", "required_startup_mode": "prepared",
                "required_environment": ["TIDEPOOL_COMPILER_MODULES", "TIDEPOOL_PREPARED_ROOT_ENTRY",
                                         "EXOMONAD_EMBEDDED_ASSET_ROOT", "TIDEPOOL_TEST_FIXTURE_ROOT"]},
            "result-delivery": {
                "tests": list(RESULT_DELIVERY_CASES), "expected_count": len(RESULT_DELIVERY_CASES),
                "ignored": False, "timeout": 1200, "compiler_mode": "owned-resident",
                "max_jobs": 2, "retain_artifacts": True, "require_confirmed_cleanup": True,
                "mode": "model_free_resident_cluster", "case_premises": RESULT_DELIVERY_CASES},
            "prepared-child": {"tests": PREPARED_CHILD_TESTS, "expected_count": len(PREPARED_CHILD_TESTS),
                               "ignored": True, "timeout": 1800,
                               "compiler_mode": "owned-resident", "require_confirmed_cleanup": True, "max_jobs": 1},
            "prepared-child-smoke": {
                "tests": ["actor_host::prepared_runtime_acceptance::production_prepared_toolset_one_child_executes_original_native_probe"],
                "expected_count": 1, "ignored": True, "timeout": 1800,
                "compiler_mode": "owned-resident", "require_confirmed_cleanup": True, "max_jobs": 1,
                "required_stdlib_mode": "catalog-backed", "required_startup_mode": "prepared",
                "required_environment": ["TIDEPOOL_COMPILER_MODULES", "TIDEPOOL_PREPARED_ROOT_ENTRY"]},
            "builtin-startup": {
                "tests": ["actor_host::prepared_runtime_acceptance::production_builtin_toolset_immediate_and_durable_launches_are_fresh"],
                "expected_count": 1, "ignored": True, "timeout": 1800,
                "compiler_mode": "owned-resident", "require_confirmed_cleanup": True, "max_jobs": 1,
                "required_stdlib_mode": "catalog-backed", "required_startup_mode": "prepared",
                "required_environment": ["TIDEPOOL_COMPILER_MODULES", "TIDEPOOL_PREPARED_ROOT_ENTRY", "TIDEPOOL_PREPARED_BUILTIN_ENTRIES"]},
            "persona-startup": {
                "tests": PERSONA_STARTUP_TESTS, "expected_count": len(PERSONA_STARTUP_TESTS),
                "ignored": False, "timeout": 1800, "compiler_mode": "owned-resident", "require_confirmed_cleanup": True,
                "max_jobs": 1, "retain_artifacts": True,
                "required_stdlib_mode": "catalog-backed", "required_startup_mode": "prepared",
                "required_environment": ["TIDEPOOL_COMPILER_MODULES", "TIDEPOOL_PREPARED_ROOT_ENTRY",
                                         "EXOMONAD_EMBEDDED_ASSET_ROOT", "TIDEPOOL_TEST_FIXTURE_ROOT"]},
            "model-call-policy": {
                "tests": MODEL_CALL_POLICY_TESTS,
                "expected_count": len(MODEL_CALL_POLICY_TESTS),
                "ignored": False, "timeout": 900, "compiler_mode": "owned-resident", "require_confirmed_cleanup": True,
                "max_jobs": 1, "retain_artifacts": True},
            "persona-release-contracts": {
                "tests": PERSONA_RELEASE_CONTRACT_TESTS,
                "expected_count": len(PERSONA_RELEASE_CONTRACT_TESTS),
                "ignored": False, "timeout": 900, "compiler_mode": "owned-resident",
                "max_jobs": 1, "retain_artifacts": True, "require_confirmed_cleanup": True,
                "required_stdlib_mode": "catalog-backed", "required_startup_mode": "prepared",
                "required_environment": ["TIDEPOOL_COMPILER_MODULES", "TIDEPOOL_PREPARED_ROOT_ENTRY",
                                         "EXOMONAD_EMBEDDED_ASSET_ROOT", "TIDEPOOL_TEST_FIXTURE_ROOT"]},
            "harness-performance": {"tests": HARNESS_PERFORMANCE_TESTS, "expected_count": 1,
                                    "ignored": True, "timeout": 1800,
                                    "compiler_mode": "owned-resident", "require_confirmed_cleanup": True, "max_jobs": 1,
                                    "retain_artifacts": True,
                                    "measurement_reporter": HARNESS_PERFORMANCE_REPORTER,
                                    "workload_cohort": "harness-eight-phase",
                                    "required_stdlib_mode": "catalog-backed",
                                    "required_startup_mode": "prepared",
                                    "required_environment": ["TIDEPOOL_COMPILER_MODULES",
                                                             "TIDEPOOL_PREPARED_ROOT_ENTRY"]},
            "harness-performance-three-actor": {
                "tests": HARNESS_THREE_ACTOR_PERFORMANCE_TESTS, "expected_count": 1,
                "ignored": True, "timeout": 2400, "compiler_mode": "owned-resident", "require_confirmed_cleanup": True,
                "max_jobs": 1, "retain_artifacts": True,
                "measurement_reporter": HARNESS_PERFORMANCE_REPORTER,
                "workload_cohort": "three-actor-capture",
                "required_stdlib_mode": "catalog-backed", "required_startup_mode": "prepared",
                "required_environment": ["TIDEPOOL_COMPILER_MODULES", "TIDEPOOL_PREPARED_ROOT_ENTRY"]},
            "harness-performance-repeat-launch": {
                "tests": ["actor_host::context_transaction_acceptance_tests::harness_usecase_performance::production_harness_prepare_once_repeated_launch"], "expected_count": 1,
                "ignored": True, "timeout": 2400, "compiler_mode": "owned-resident", "require_confirmed_cleanup": True,
                "max_jobs": 1, "retain_artifacts": True,
                "measurement_reporter": HARNESS_PERFORMANCE_REPORTER, "workload_cohort": "prepare-once-repeated-launch",
                "required_stdlib_mode": "catalog-backed", "required_startup_mode": "prepared",
                "required_environment": ["TIDEPOOL_COMPILER_MODULES", "TIDEPOOL_PREPARED_ROOT_ENTRY", "TIDEPOOL_PREPARED_BUILTIN_ENTRIES"]},
            "harness-performance-notebook-reuse": {
                "tests": ["actor_host::context_transaction_acceptance_tests::harness_usecase_performance::production_harness_notebook_a_a_b_a"], "expected_count": 1,
                "ignored": True, "timeout": 2400, "compiler_mode": "owned-resident", "require_confirmed_cleanup": True,
                "max_jobs": 1, "retain_artifacts": True,
                "measurement_reporter": HARNESS_PERFORMANCE_REPORTER, "workload_cohort": "notebook-a-a-b-a",
                "required_stdlib_mode": "catalog-backed", "required_startup_mode": "prepared",
                "required_workspace_route": "prepared-workspace",
                "required_environment": ["TIDEPOOL_COMPILER_MODULES", "TIDEPOOL_PREPARED_ROOT_ENTRY", "TIDEPOOL_PREPARED_BUILTIN_ENTRIES"]},
            "harness-performance-persona": {
                "tests": ["actor_host::context_transaction_acceptance_tests::harness_usecase_performance::production_harness_persona_workbench_history"], "expected_count": 1,
                "ignored": True, "timeout": 2400, "compiler_mode": "owned-resident", "require_confirmed_cleanup": True,
                "max_jobs": 1, "retain_artifacts": True,
                "measurement_reporter": HARNESS_PERFORMANCE_REPORTER, "workload_cohort": "persona-workbench",
                "required_stdlib_mode": "catalog-backed", "required_startup_mode": "prepared",
                "required_workspace_route": "prepared-workspace",
                "required_environment": ["TIDEPOOL_COMPILER_MODULES", "TIDEPOOL_PREPARED_ROOT_ENTRY", "TIDEPOOL_PREPARED_BUILTIN_ENTRIES"]},
            "harness-performance-concurrent-children": {
                "tests": ["actor_host::scripted_three_actor_performance::production_harness_two_children_execute_concurrently"], "expected_count": 1,
                "ignored": True, "timeout": 2400, "compiler_mode": "owned-resident", "require_confirmed_cleanup": True,
                "max_jobs": 1, "retain_artifacts": True,
                "measurement_reporter": HARNESS_PERFORMANCE_REPORTER, "workload_cohort": "two-children-concurrent",
                "required_stdlib_mode": "catalog-backed", "required_startup_mode": "prepared",
                "required_environment": ["TIDEPOOL_COMPILER_MODULES", "TIDEPOOL_PREPARED_ROOT_ENTRY", "TIDEPOOL_PREPARED_BUILTIN_ENTRIES"]},
            "deepseek-offline-hosted": {
                "tests": ["actor_host::deepseek_offline_acceptance::hosted_deepseek_edits_tests_and_joins_two_workers"],
                "expected_count": 1, "ignored": True, "timeout": 1800,
                "compiler_mode": "owned-resident", "max_jobs": 1,
                "minimum_compiler_workers": 2,
                "required_foreground_jobs": 1, "required_preparation_jobs": 1,
                "retain_artifacts": True, "require_confirmed_cleanup": True,
                "required_stdlib_mode": "catalog-backed", "required_startup_mode": "prepared",
                "required_environment": ["TIDEPOOL_COMPILER_MODULES", "TIDEPOOL_PREPARED_ROOT_ENTRY",
                                         "EXOMONAD_EMBEDDED_ASSET_ROOT", "TIDEPOOL_TEST_FIXTURE_ROOT",
                                         *OFFLINE_COMPILERS]},
            "m3-recursive": {
                "tests": M3_RECURSIVE_TESTS, "expected_count": len(M3_RECURSIVE_TESTS),
                "ignored": True, "timeout": 1800, "compiler_mode": "owned-resident", "require_confirmed_cleanup": True,
                "max_jobs": 1, "retain_artifacts": True,
                "required_stdlib_mode": "catalog-backed", "required_startup_mode": "prepared",
                "required_environment": ["TIDEPOOL_COMPILER_MODULES", "TIDEPOOL_PREPARED_ROOT_ENTRY"]},
            "skill-workflow": {
                "tests": [
                    "actor_host::documentation_tests::actor_reuse_skill_recipe_retains_typed_request_history",
                    "actor_host::documentation_tests::routing_skill_recipe_executes_the_published_record_join",
                    "actor_host::documentation_tests::notebook_forms_skill_recipe_executes_published_authoring_forms",
                    "actor_host::documentation_tests::jev_skill_recipe_executes_the_published_packets",
                ],
                "expected_count": 4, "ignored": False, "timeout": 1800,
                "compiler_mode": "owned-resident", "require_confirmed_cleanup": True, "max_jobs": 1,
                "retain_artifacts": True,
                "required_stdlib_mode": "catalog-backed", "required_startup_mode": "prepared",
                "required_environment": ["TIDEPOOL_COMPILER_MODULES", "TIDEPOOL_PREPARED_ROOT_ENTRY"]}}

def sha256(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as source:
        for block in iter(lambda: source.read(1024 * 1024), b""):
            digest.update(block)
    return digest.hexdigest()

def write_json(path: Path, value: dict) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(value, indent=2, sort_keys=True) + "\n")

def write_private_json(path: Path, value: dict) -> None:
    """Atomically publish one owner receipt readable only by its Unix owner."""
    path.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
    fd, temporary = tempfile.mkstemp(prefix=f".{path.name}.", dir=path.parent)
    output = None
    try:
        os.fchmod(fd, 0o600)
        output = os.fdopen(fd, "w")
        fd = None
        json.dump(value, output, indent=2, sort_keys=True)
        output.write("\n")
        output.flush()
        os.fsync(output.fileno())
        closing, output = output, None
        closing.close()
        os.replace(temporary, path)
        os.chmod(path, 0o600)
        _sync_directory(path.parent)
    except BaseException as primary:
        secondary = []
        if output is not None or fd is not None:
            try:
                if output is not None:
                    output.close()
                else:
                    os.close(fd)
            except BaseException as error:
                error.add_note("private receipt cleanup stage: close temporary output")
                secondary.append(error)
        try:
            os.unlink(temporary)
        except FileNotFoundError:
            pass
        except BaseException as error:
            error.add_note("private receipt cleanup stage: unlink temporary output")
            secondary.append(error)
        if secondary:
            if primary.__cause__ is not None:
                secondary.insert(0, primary.__cause__)
            raise primary from BaseExceptionGroup("private receipt cleanup failures", secondary)
        raise


def _sync_directory(path: Path) -> None:
    descriptor = os.open(path, os.O_RDONLY | os.O_DIRECTORY)
    try:
        os.fsync(descriptor)
    finally:
        os.close(descriptor)

def process_start_identity(pid: int) -> dict:
    """Bind a local PID to this boot and its kernel start-time tick."""
    fields = Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()
    if len(fields) <= 19:
        raise ValueError(f"/proc/{pid}/stat is truncated")
    return {
        "boot_id": Path("/proc/sys/kernel/random/boot_id").read_text().strip(),
        "start_time_ticks": int(fields[19]),
    }

def cancel_qualification(receipt_path: Path) -> str:
    """Signal only the qualification owner bound by this private receipt."""
    if not hasattr(os, "pidfd_open") or not hasattr(signal, "pidfd_send_signal"):
        raise OSError("safe qualification cancellation requires Linux pidfd support")
    def read_private_receipt():
        flags = os.O_RDONLY | getattr(os, "O_CLOEXEC", 0) | getattr(os, "O_NOFOLLOW", 0)
        receipt_fd = os.open(receipt_path, flags)
        try:
            metadata = os.fstat(receipt_fd)
            if not stat.S_ISREG(metadata.st_mode):
                raise ValueError("qualification owner receipt must be a regular file")
            if metadata.st_uid != os.getuid() or metadata.st_mode & 0o077:
                raise ValueError("qualification owner receipt must be private to the current user")
            with os.fdopen(receipt_fd, "r") as source:
                receipt_fd = -1
                return json.load(source)
        finally:
            if receipt_fd >= 0:
                os.close(receipt_fd)

    receipt = read_private_receipt()
    owner = receipt.get("owner")
    if (receipt.get("schema") != 1 or not isinstance(owner, dict)
            or type(owner.get("pid")) is not int or not 0 < owner["pid"] < (1 << 31)
            or not isinstance(owner.get("start_identity"), dict)):
        raise ValueError("qualification owner receipt lacks its process identity")
    pid = owner["pid"]
    try:
        pidfd = os.pidfd_open(pid, 0)
    except ProcessLookupError:
        return "owner_already_exited"
    try:
        if process_start_identity(pid) != owner["start_identity"]:
            raise ValueError("qualification owner PID no longer matches the receipt start identity")
        current_receipt = read_private_receipt()
        current_owner = current_receipt.get("owner", {})
        if (current_owner.get("pid") != pid
                or current_owner.get("start_identity") != owner["start_identity"]):
            raise ValueError("qualification owner identity changed in the running receipt")
        if current_receipt.get("status") not in ("running", "cancellation_requested"):
            return "qualification_not_running"
        status = Path(f"/proc/{pid}/status").read_text()
        uid_line = next(line for line in status.splitlines() if line.startswith("Uid:"))
        if int(uid_line.split()[1]) != os.getuid():
            raise ValueError("qualification owner is not owned by the current user")
        try:
            signal.pidfd_send_signal(pidfd, signal.SIGTERM, None, 0)
        except ProcessLookupError:
            return "owner_already_exited"
        return "signal_sent"
    finally:
        os.close(pidfd)

def _forward_runner_signal(process, identity: dict | None, signum: int) -> str:
    if process.poll() is not None:
        return "runner_already_exited"
    if identity is None:
        return "runner_identity_unavailable"
    try:
        if process_start_identity(process.pid) != identity:
            return "runner_identity_mismatch"
    except (OSError, ValueError):
        return "runner_identity_unavailable"
    try:
        os.kill(process.pid, signum)
    except ProcessLookupError:
        return "runner_already_exited"
    except OSError:
        return "forward_failed"
    return "forwarded"


class _QualificationSignalOwner:
    """Keep cancellation ownership through publication of the runner result."""

    def __init__(self):
        self.depth = 0
        self.phase = "running"
        self.process = None
        self.runner_identity = None
        self.receipt = None
        self.receipt_path = None
        self.dirty = False

    def bind(self, receipt_path: Path, receipt: dict) -> None:
        self.receipt_path = receipt_path
        self.receipt = receipt
        receipt["owner_state"] = self.phase

    def runner_started(self, process, identity: dict | None) -> None:
        self.process = process
        self.runner_identity = identity

    def request(self, signum: int) -> None:
        event = {"signal": signum, "name": signal.Signals(signum).name,
                 "forwarding_status": "pending"}
        if self.receipt is not None:
            self.receipt.setdefault("cancellation_requests", []).append(event)
            self.dirty = True
        if self.phase in ("reaped", "published"):
            event["forwarding_status"] = "runner_already_exited"
        elif self.process is not None:
            event["forwarding_status"] = _forward_runner_signal(
                self.process, self.runner_identity, signum)

    def persist_dirty(self) -> None:
        while self.dirty and self.receipt_path is not None:
            self.dirty = False
            try:
                write_private_json(self.receipt_path, self.receipt)
            except OSError:
                self.dirty = True
                return


_active_qualification_signal_owner = None
_qualification_signal_handlers = None


def _acquire_qualification_signal_owner():
    global _active_qualification_signal_owner, _qualification_signal_handlers
    owner = _active_qualification_signal_owner
    if owner is None:
        owner = _QualificationSignalOwner()

        def forward(signum, _frame):
            owner.request(signum)

        prior_handlers = {}
        try:
            for signum in (signal.SIGINT, signal.SIGTERM):
                prior_handlers[signum] = signal.signal(signum, forward)
        except BaseException:
            for signum, handler in prior_handlers.items():
                signal.signal(signum, handler)
            raise
        _active_qualification_signal_owner = owner
        _qualification_signal_handlers = prior_handlers
    owner.depth += 1
    return owner


def _release_qualification_signal_owner(owner) -> None:
    global _active_qualification_signal_owner, _qualification_signal_handlers
    owner.depth -= 1
    if owner.depth:
        return
    owner.persist_dirty()
    for signum, handler in (_qualification_signal_handlers or {}).items():
        signal.signal(signum, handler)
    _qualification_signal_handlers = None
    _active_qualification_signal_owner = None


@contextmanager
def qualification_signal_owner():
    """Acquire the process signal owner, reusing it across nested API scopes."""
    owner = _acquire_qualification_signal_owner()
    try:
        yield owner
    finally:
        _release_qualification_signal_owner(owner)

def run_owned_qualification_runner(command: list[str], environment: dict, stdout, stderr,
                                   receipt_path: Path, descriptor_path: Path,
                                   descriptor: dict, cohort: str) -> tuple[subprocess.CompletedProcess, dict]:
    """Own the isolated runner until its retained result and cleanup are observable."""
    with qualification_signal_owner() as signal_owner:
        return _run_owned_qualification_runner(command, environment, stdout, stderr,
                                               receipt_path, descriptor_path,
                                               descriptor, cohort, signal_owner)


def _run_owned_qualification_runner(command: list[str], environment: dict, stdout, stderr,
                                    receipt_path: Path, descriptor_path: Path,
                                    descriptor: dict, cohort: str,
                                    signal_owner: _QualificationSignalOwner) -> tuple[subprocess.CompletedProcess, dict]:
    owner_pid = os.getpid()
    receipt = {
        "schema": 1,
        "status": "starting",
        "descriptor": str(descriptor_path.absolute()),
        "descriptor_sha256": sha256(descriptor_path),
        "source_oid": descriptor["source_oid"],
        "harness_revision": descriptor["harness_revision"],
        "cohort": cohort,
        "output_directory": str(receipt_path.parent),
        "owner": {"pid": owner_pid, "start_identity": process_start_identity(owner_pid)},
        "runner": None,
        "cancellation_requests": [],
        "runner_reaped": False,
        "owner_state": "running",
    }
    os.chmod(receipt_path.parent, 0o700)
    write_private_json(receipt_path, receipt)
    process = None
    runner_identity = None
    cancellation_requests = receipt["cancellation_requests"]
    published_request_count = 0
    signal_owner.bind(receipt_path, receipt)

    publication_failure = None

    def publish_receipt():
        nonlocal publication_failure
        try:
            write_private_json(receipt_path, receipt)
        except BaseException as error:
            publication_failure = error
            receipt["receipt_publication_error"] = {
                "type": type(error).__name__, "message": str(error),
                "errno": getattr(error, "errno", None),
                "observed_owner_state": receipt["owner_state"],
            }
            raise

    def publish_request_state():
        nonlocal published_request_count
        generation = len(cancellation_requests)
        publish_receipt()
        published_request_count = generation

    try:
        process = subprocess.Popen(command, env=environment, stdout=stdout, stderr=stderr,
                                   start_new_session=True)
        try:
            runner_identity = process_start_identity(process.pid)
        except (OSError, ValueError):
            runner_identity = None
        receipt["runner"] = {"pid": process.pid, "start_identity": runner_identity}
        signal_owner.runner_started(process, runner_identity)
        if runner_identity is None:
            # Keep ownership with this exact Popen child even if procfs could
            # not provide the stronger externally verifiable identity.
            process.send_signal(signal.SIGTERM)
            receipt["status"] = "runner_identity_unavailable"
            receipt["error"] = "could not bind runner PID to boot and start identity"
            try:
                process.wait(timeout=5)
                receipt["runner_reaped"] = True
            except subprocess.TimeoutExpired:
                receipt["runner_reap_status"] = "unconfirmed"
            publish_receipt()
            raise RuntimeError(receipt["error"])
        receipt["status"] = "running"
        publish_receipt()
        for event in cancellation_requests:
            if event["forwarding_status"] in ("pending", "runner_identity_unavailable"):
                event["forwarding_status"] = _forward_runner_signal(process, runner_identity,
                                                                      event["signal"])
        if any(event["forwarding_status"] == "forwarded" for event in cancellation_requests):
            receipt["status"] = "cancellation_requested"
            publish_request_state()
        while True:
            try:
                returncode = process.wait(timeout=0.2)
                break
            except subprocess.TimeoutExpired:
                has_forwarded_request = any(event["forwarding_status"] == "forwarded"
                                            for event in cancellation_requests)
                state_changed = (len(cancellation_requests) != published_request_count
                                 or has_forwarded_request and receipt["status"] != "cancellation_requested")
                if state_changed:
                    if has_forwarded_request:
                        receipt["status"] = "cancellation_requested"
                    publish_request_state()
        receipt["runner_reaped"] = True
        receipt["runner_exit_code"] = returncode
        signal_owner.phase = "reaped"
        receipt["owner_state"] = "reaped"
        confirmed_interruptions = [
            event for event in cancellation_requests
            if event["forwarding_status"] == "forwarded"
            and returncode == 128 + event["signal"]
        ]
        receipt["confirmed_interruptions"] = confirmed_interruptions
        receipt["status"] = "interrupted" if confirmed_interruptions else "finished"
        receipt["interruption_signal"] = (confirmed_interruptions[0]["signal"]
                                           if confirmed_interruptions else None)
        publish_receipt()
        return subprocess.CompletedProcess(command, returncode), receipt
    except BaseException as error:
        publication_failed = publication_failure is error
        receipt["failure_stage"] = ("receipt_publication" if publication_failed else
                                    "completion_assessment" if receipt["runner_reaped"] else
                                    "runner_spawn_or_wait")
        if not receipt["runner_reaped"]:
            signal_owner.phase = "failed"
            receipt["owner_state"] = "failed"
            receipt["status"] = ("receipt_publication_failed" if publication_failed else
                                 "runner_spawn_or_wait_failed")
        receipt["error"] = f"{type(error).__name__}: {error}"
        if process is not None and not receipt["runner_reaped"]:
            receipt["runner"] = {"pid": process.pid, "start_identity": runner_identity}
            if process.poll() is None:
                status = _forward_runner_signal(process, runner_identity, signal.SIGTERM)
                receipt["failure_cleanup_signal_status"] = status
                try:
                    process.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    receipt["runner_reap_status"] = "unconfirmed"
            receipt["runner_reaped"] = process.poll() is not None
            if receipt["runner_reaped"]:
                receipt["runner_exit_code"] = process.returncode
            elif receipt.get("runner_reap_status") is None:
                receipt["runner_reap_status"] = "unconfirmed"
        elif process is None:
            receipt["runner_reap_status"] = "not_started"
        if receipt["runner_reaped"]:
            signal_owner.phase = "reaped"
            receipt["owner_state"] = "reaped"
            receipt.setdefault("runner_exit_code", process.returncode)
        receipt["cancellation_requests"] = cancellation_requests
        try:
            write_private_json(receipt_path, receipt)
        except BaseException as publication_error:
            publication_error.add_note("qualification failure receipt publication failed")
            secondary = ([error.__cause__] if error.__cause__ is not None else []) + [publication_error]
            raise error from BaseExceptionGroup("qualification receipt secondary failures", secondary)
        raise

def inventory(root: Path, excluded=()) -> dict:
    """Bind copied bytes and declared immutable closure references, including modes."""
    entries = {}
    for path in sorted(root.rglob("*")):
        relative = path.relative_to(root).as_posix()
        if relative in excluded:
            continue
        if path.is_symlink():
            resolved = path.resolve(strict=True)
            if not (resolved.is_relative_to(root) or str(resolved).startswith("/nix/store/")):
                raise ValueError(f"runtime input escapes the bundle and declared Nix closure: {path} -> {resolved}")
            item = {"kind": "symlink", "target": os.readlink(path), "resolved": str(resolved)}
            if resolved.is_file():
                item.update(sha256=sha256(resolved), bytes=resolved.stat().st_size)
        elif path.is_file():
            item = {"kind": "file", "sha256": sha256(path), "bytes": path.stat().st_size,
                    "executable": bool(path.stat().st_mode & 0o111)}
        elif path.is_dir():
            item = {"kind": "directory"}
        else:
            raise ValueError(f"unsupported runtime input: {path}")
        entries[relative] = item
    return entries

def digest_inventory(entries: dict) -> str:
    return hashlib.sha256(json.dumps(entries, sort_keys=True, separators=(",", ":")).encode()).hexdigest()

def nix_path(path: Path) -> Path:
    resolved = path.resolve(strict=True)
    if not str(resolved).startswith("/nix/store/"):
        raise ValueError(f"toolchain inputs must be declared immutable Nix paths: {path}")
    return resolved


def offline_compilers(selection: dict) -> dict:
    """Exact declared executables; NAR identity and retention belong to the closure owner."""
    if not isinstance(selection, dict) or set(selection) != set(OFFLINE_COMPILERS):
        raise ValueError("offline qualification requires both declared compiler executables")
    result = {}
    for name, value in selection.items():
        if not isinstance(value, str) or not Path(value).is_absolute():
            raise ValueError(f"offline compiler must be an absolute executable: {name}")
        selected = nix_path(Path(value))
        if not selected.is_file() or not os.access(selected, os.X_OK):
            raise ValueError(f"offline compiler is not executable: {name}")
        result[name] = str(selected)
    return result


def browser_node_executable(path: Path) -> Path:
    """The browser process executes Node; its driver script is a data argument."""
    selected = nix_path(path)
    if not selected.is_file() or not os.access(selected, os.X_OK):
        raise ValueError(f"browser Node is not an executable file: {selected}")
    return selected


def native_runtime_tools(path: Path) -> Path:
    """Validate the executable closure used by the supported native runtime."""
    tools = nix_path(path)
    for name in REQUIRED_RUNTIME_EXECUTABLES:
        executable = tools / "bin" / name
        if not executable.is_file() or not os.access(executable, os.X_OK):
            raise ValueError(f"declared native runtime tools lack executable {name}: {executable}")
        nix_path(executable)
    return tools

def store_root(path: Path) -> Path:
    return Path(*nix_path(path).parts[:4])

_package_child_libc = None


def _package_subprocess(command, *, stdout_only=False, **options):
    """Run one direct package-provider child with its actual parent's lifetime.

    The sealed provider is synchronous. Python preexec hooks are unsafe with
    other threads, so refuse before fork if the kernel observes another thread.
    The normal subprocess owner still waits, including its timeout kill/wait.
    Parent death only kills this direct child: it proves neither an observed
    reap nor cancellation of requests already sent to the shared Nix daemon.
    """
    global _package_child_libc
    if sys.platform != "linux":
        raise OSError("package-provider child ownership requires Linux")
    if "preexec_fn" in options or "executable" in options or options.get("shell"):
        raise ValueError("package-provider child must execute its exact declared program")
    if not command or not os.path.isabs(executable := os.fspath(command[0])):
        raise ValueError("package-provider child requires its declared absolute executable")
    if _package_child_libc is None:
        library = ctypes.CDLL(None, use_errno=True)
        library.prctl.argtypes = [ctypes.c_int, ctypes.c_ulong, ctypes.c_ulong,
                                  ctypes.c_ulong, ctypes.c_ulong]
        library.prctl.restype = ctypes.c_int
        library.getppid.argtypes = []
        library.getppid.restype = ctypes.c_int
        _package_child_libc = library
    library = _package_child_libc
    if len(os.listdir("/proc/self/task")) != 1:
        raise RuntimeError("package-provider child spawn requires one kernel thread")
    parent = os.getpid()

    def inherit_parent_lifetime():
        # Linux clears this setting at fork. Arm before checking the captured
        # parent, so parent exit on either side of prctl prevents execution.
        if library.prctl(1, signal.SIGKILL, 0, 0, 0) != 0 or library.getppid() != parent:
            os._exit(125)
        try:
            metadata = os.stat(executable)
            if (not stat.S_ISREG(metadata.st_mode)
                    or metadata.st_mode & (stat.S_ISUID | stat.S_ISGID)):
                os._exit(126)
            try:
                os.getxattr(executable, "security.capability")
            except OSError as error:
                if error.errno not in (errno.ENODATA, errno.ENOTSUP):
                    os._exit(126)
            else:
                # Privileged exec can clear PDEATHSIG. Declared nix-store is
                # unprivileged; special exec and later credential changes are
                # outside this direct-child lifetime contract.
                os._exit(126)
        except OSError:
            os._exit(126)

    operation = subprocess.check_output if stdout_only else subprocess.run
    return operation(command, preexec_fn=inherit_parent_lifetime, **options)


def nix_metadata(tools: Path, roots: list[str]) -> dict:
    executable = str(tools / "bin/nix-store")
    closure = sorted(set(_package_subprocess(
        [executable, "--query", "--requisites", *roots], stdout_only=True, text=True, timeout=60).splitlines()))
    hashes = _package_subprocess(
        [executable, "--query", "--hash", *closure], stdout_only=True, text=True, timeout=60).splitlines()
    if len(hashes) != len(closure) or not closure or any(not value.startswith("sha256:") for value in hashes):
        raise ValueError("declared Nix closure lacks complete SHA-256 NAR evidence")
    return {"roots": roots, "closure": closure, "nar_hashes": dict(zip(closure, hashes))}

def pin_nix_closure(root: Path, tools: Path, selected: list[Path]) -> tuple[dict, list[dict]]:
    roots = sorted({str(owner) for path in selected for owner in _package_nix_roots(path)})
    pinned = []
    for selected_root in roots:
        target = root / "share/exomonad/gc-roots" / hashlib.sha256(selected_root.encode()).hexdigest()
        target.parent.mkdir(parents=True, exist_ok=True)
        command = [str(tools / "bin/nix-store"), "--add-root", str(target), "--indirect", "--realise", selected_root]
        subprocess.run(command, check=True, capture_output=True, timeout=60)
        if not _package_root_present({"path": str(target), "store_path": selected_root}):
            raise ValueError(f"Nix did not retain the requested deployment root: {target}")
        pinned.append({"path": str(target), "store_path": selected_root, "command": command, "exit_code": 0})
    verify_registered_gc_roots(tools, pinned)
    return nix_metadata(tools, roots), pinned


# These are bounded service-control messages, not a package database format.
PACKAGE_PROFILE_LIMIT = 16 * 1024 * 1024
PACKAGE_PROFILE_DOMAIN = b"Tidepool GHC supported package profile v2\0"
PACKAGE_SOURCE_DOMAIN = b"Tidepool compiler service package source v1\0"
PACKAGE_ROOTED_ENVIRONMENT = (
    "TIDEPOOL_COMPILER_PACKAGE_PROFILE", "TIDEPOOL_COMPILER_PACKAGE_PROFILE_SHA256",
    "TIDEPOOL_COMPILER_SERVICE_EPOCH", "TIDEPOOL_COMPILER_PACKAGE_SOURCE_ID",
    "TIDEPOOL_COMPILER_PACKAGE_PROFILE_ID", "TIDEPOOL_COMPILER_WORKER_INSTANCE",
)


class _PackageProfileReader:
    def __init__(self, body: bytes):
        if len(body) > PACKAGE_PROFILE_LIMIT:
            raise ValueError(f"package profile has {len(body)} bytes; bound {PACKAGE_PROFILE_LIMIT}")
        self.body, self.position = body, 0

    def take(self, size: int) -> bytes:
        end = self.position + size
        if end > len(self.body):
            raise ValueError("truncated package profile")
        value, self.position = self.body[self.position:end], end
        return value

    def count(self, minimum_bytes: int) -> int:
        count = struct.unpack("<I", self.take(4))[0]
        if count > (len(self.body) - self.position) // minimum_bytes:
            raise ValueError("package profile count exceeds remaining bytes")
        return count

    def text(self) -> str:
        size = struct.unpack("<I", self.take(4))[0]
        value = self.take(size).decode("utf-8")
        if not value or "\0" in value:
            raise ValueError("empty or NUL-containing package profile field")
        return value

    def finish(self) -> None:
        if self.position != len(self.body):
            raise ValueError("trailing package profile bytes")


def _package_frame(value: bytes | str) -> bytes:
    value = value.encode() if isinstance(value, str) else value
    return struct.pack("<I", len(value)) + value


def package_profile_facts(body: bytes) -> dict:
    """Read the actual worker's closed GHC facts; never guess package.conf expansion."""
    reader = _PackageProfileReader(body)
    if reader.take(8) != b"TPGHC002":
        raise ValueError("unsupported GHC package profile")
    result = dict(zip(("ghc_version", "target", "libdir", "global_database"),
                      (reader.text() for _ in range(4))))
    units = []
    for _ in range(reader.count(24)):
        unit = {"unit_id": reader.text(), "abi": reader.text()}
        for field in ("import_dirs", "static_library_dirs", "dynamic_library_dirs", "include_dirs"):
            unit[field] = [reader.text() for _ in range(reader.count(5))]
        units.append(unit)
    reader.finish()
    if not units or [u["unit_id"] for u in units] != sorted({u["unit_id"] for u in units}):
        raise ValueError("GHC package profile requires nonempty sorted unique actual units")
    result["units"] = units
    return result


def _package_nix_roots(path: Path) -> list[Path]:
    """Retain each immutable alias owner as well as its target; no mutable hops."""
    pending = path.parts
    if pending[:3] != ("/", "nix", "store") or len(pending) < 4:
        raise ValueError(f"supported package path is outside immutable Nix storage: {path}")
    pending, current, roots, links = list(pending[3:]), Path("/nix/store"), set(), 0
    while pending:
        component = pending.pop(0)
        if component == "..":
            if current == Path("/nix/store"):
                raise ValueError(f"supported package alias crosses mutable storage: {path}")
            current = current.parent
            continue
        current /= component
        roots.add(Path(*current.parts[:4]))
        info = current.lstat()
        if stat.S_ISLNK(info.st_mode):
            links += 1
            if links > 40:  # Linux pathname-resolution symlink limit.
                raise ValueError(f"supported package path exceeds symlink resolution limit: {path}")
            target = Path(os.readlink(current))
            if target.is_absolute():
                if target.parts[:3] != ("/", "nix", "store") or len(target.parts) < 4:
                    raise ValueError(f"supported package alias crosses mutable storage: {current}")
                pending = list(target.parts[3:]) + pending
                current = Path("/nix/store")
            else:
                pending = list(target.parts) + pending
                current = current.parent
        elif pending and not stat.S_ISDIR(info.st_mode):
            raise ValueError(f"supported package path traverses a non-directory: {current}")
    if len(current.parts) < 4:
        raise ValueError(f"supported package path names the whole Nix store: {path}")
    return sorted(roots)


def _package_profile_paths(facts: dict) -> list[Path]:
    values = [facts["libdir"], facts["global_database"]]
    values += [path for unit in facts["units"]
               for field in ("import_dirs", "static_library_dirs", "dynamic_library_dirs", "include_dirs")
               for path in unit[field]]
    result = []
    for value in values:
        path = Path(value)
        result.extend(_package_nix_roots(path))
    # GHC's fixed settings file may be an immutable Nix symlink. Its issuer
    # path and canonical target are both covered; mutable/external aliases fail.
    settings = Path(facts["libdir"]) / "settings"
    result.extend(_package_nix_roots(settings))
    return result


def _package_environment(ghc_libdir: Path) -> dict:
    for name in ("LD_PRELOAD", "LD_AUDIT", "LD_LIBRARY_PATH"):
        if os.environ.get(name):
            raise ValueError(f"supported package profile refuses ambient {name}")
    environment = execution_environment({"environment": {"TIDEPOOL_GHC_LIBDIR": str(ghc_libdir)}})
    for name in (*PACKAGE_ROOTED_ENVIRONMENT, "TIDEPOOL_COMPILER_SERVICE_SOURCE_CONFIG", "TIDEPOOL_COMPILER_SERVICE_SOURCE_CONFIG_SHA256", "LD_PRELOAD", "LD_AUDIT", "LD_LIBRARY_PATH"):
        environment.pop(name, None)
    return environment


def _package_loader_roots(programs: list[Path], environment: dict) -> list[Path]:
    result = []
    for program in programs:
        interpreter = elf_interpreter(program)
        if interpreter is None:
            continue
        loader = nix_path(Path(interpreter))
        result.extend(_package_nix_roots(Path(interpreter)))
        loaded = subprocess.run([str(loader), "--list", str(program)], env=environment,
                                capture_output=True, text=True, check=True, timeout=60)
        if "not found" in loaded.stdout:
            raise ValueError(f"unresolved supported package loader dependency: {program}")
        for match in re.finditer(r"(?:=>\s+)?(/[^\s]+)\s+\(0x", loaded.stdout):
            result.extend(_package_nix_roots(Path(match[1])))
    return result


def _package_nar_bytes(tools: Path, closure: list[str]) -> int:
    values = _package_subprocess([str(tools / "bin/nix-store"), "--query", "--size", *closure],
                                 stdout_only=True, text=True, timeout=60).splitlines()
    if len(values) != len(closure) or any(not value.isdecimal() for value in values):
        raise ValueError("package closure lacks complete NAR serialized size evidence")
    return sum(map(int, values))


def _package_source_id(record: dict) -> str:
    facts = {key: value for key, value in record.items() if key != "source_id"}
    return hashlib.sha256(PACKAGE_SOURCE_DOMAIN + _canonical_json(facts)).hexdigest()


def declare_compiler_service_source(args) -> Path:
    """Declare one supported profile. Retention starts only at actual service acquisition."""
    tools, libdir = native_runtime_tools(args.runtime_tools), nix_path(args.ghc_libdir)
    frontend, worker = args.frontend.resolve(strict=True), args.worker.resolve(strict=True)
    output = args.output.absolute()
    if output != output.resolve():
        raise ValueError("compiler service declaration requires a canonical final output path")
    output.mkdir(parents=True, exist_ok=False)
    environment = _package_environment(libdir)
    authority_path = output / "compiler-deployment.json"
    subprocess.run([str(frontend), "--compiler-deployment-manifest", str(authority_path)],
                   env={**environment, "TIDEPOOL_EXTRACT_WORKER": str(worker)}, check=True, timeout=60)
    authority = json.loads(authority_path.read_text())
    if (authority.get("schema") != 2 or authority.get("package_source") != {"kind": "observation-only"}
            or any(authority.get(key) != str(value) for key, value in
            (("frontend_path", frontend), ("worker_path", worker), ("ghc_libdir", libdir)))):
        raise ValueError("compiler service declaration does not match actual frontend/worker/libdir")
    with tempfile.TemporaryFile() as captured:
        subprocess.run([str(worker), "--capture-supported-package-profile-v2"], env=environment,
                       stdout=captured, check=True, timeout=120)
        captured.seek(0)
        body = captured.read(PACKAGE_PROFILE_LIMIT + 1)
    facts = package_profile_facts(body)
    if facts["libdir"] != str(libdir):
        raise ValueError("captured GHC profile used another libdir")
    selected = _package_profile_paths(facts)
    selected += [tools]
    # The configured compiler's own iserv participates in package/native loading.
    iserv = libdir.parent / "bin/ghc-iserv"
    if not iserv.is_file():
        raise ValueError(f"supported compiler lacks its fixed ghc-iserv: {iserv}")
    selected += [*_package_nix_roots(iserv), *_package_loader_roots([frontend, worker, iserv], environment)]
    python = nix_path(tools / "bin/python3")
    python_roots = _package_nix_roots(python)
    if len(python_roots) != 1:
        raise ValueError("provider Python requires one canonical Nix object")
    provider_guard = str(python_roots[0])
    roots = sorted({provider_guard, *(str(root) for path in selected for root in _package_nix_roots(path))})
    # TPSPF001 admits canonical top-level objects; aliases within those objects
    # retain their source and target roots through the single route validator.
    if any(Path(root).resolve(strict=True) != Path(root) for root in roots):
        raise ValueError("supported package profile requires canonical top-level Nix objects")
    closure = nix_metadata(tools, roots)
    if any(Path(root).resolve(strict=True) != Path(root) for root in closure["closure"]):
        raise ValueError("supported package profile requires canonical top-level closure objects")
    wrapper = (b"TPSPF001" + _package_frame(body) + struct.pack("<I", len(closure["closure"]))
               + b"".join(_package_frame(path) for path in closure["closure"]))
    if len(wrapper) > PACKAGE_PROFILE_LIMIT:
        raise ValueError(f"package profile wrapper has {len(wrapper)} bytes; bound {PACKAGE_PROFILE_LIMIT}")
    profile = output / "compiler-package-profile-v1"
    profile.write_bytes(wrapper)
    profile_hash = sha256(profile)
    profile_store = subprocess.check_output(
        [str(tools / "bin/nix-store"), "--print-fixed-path", "sha256", profile_hash, profile.name],
        text=True, timeout=60).strip()
    if not re.fullmatch(r"/nix/store/[a-z0-9]{32}-compiler-package-profile-v1", profile_store):
        raise ValueError("Nix did not predict the immutable package profile path")
    provider = output / "qualification.py"
    shutil.copyfile(Path(__file__).resolve(), provider)
    record = {
        "schema": 2, "kind": "compiler-service-package-source", "build_profile": args.profile,
        "frontend_path": str(frontend), "frontend_sha256": sha256(frontend),
        "worker_path": str(worker), "worker_sha256": sha256(worker),
        "producer_identity": authority["producer_identity"],
        "consumed_worker_identity": authority["consumed_worker_identity"],
        "ghc_libdir": str(libdir), "runtime_tools": str(tools),
        "provider_path": str(provider), "provider_sha256": sha256(provider),
        "python_path": str(python), "provider_guard_store_path": provider_guard,
        "python_sha256": sha256(python),
        "profile_path": str(profile), "profile_sha256": profile_hash,
        "profile_store_path": profile_store,
        "profile_id": hashlib.sha256(PACKAGE_PROFILE_DOMAIN + body).hexdigest(),
        "capture_bytes": len(body), "profile_bytes": len(wrapper), "profile_bound_bytes": PACKAGE_PROFILE_LIMIT,
        "nix_closure": closure, "acquisition_roots": sorted({*roots, provider_guard, profile_store}),
        "nar_serialized_bytes": _package_nar_bytes(tools, closure["closure"]),
    }
    frozen_descriptor = getattr(args, "frozen_descriptor", None)
    record["declaration"] = ({"kind": "frozen-native-bundle", "descriptor": str(frozen_descriptor),
                              "source_oid": args.source_oid, "build_contract_sha256": args.build_contract_sha256}
                             if frozen_descriptor is not None else {"kind": "declared-native-configuration"})
    record["source_id"] = _package_source_id(record)
    record_path = output / "compiler-service-source.json"
    write_json(record_path, record)
    configuration = (b"TPSCF002" + bytes([int(frozen_descriptor is not None)]) + _package_frame(record["python_path"])
                     + bytes.fromhex(record["python_sha256"])
                     + _package_frame(str(provider)) + bytes.fromhex(record["provider_sha256"])
                     + _package_frame(str(record_path))
                     + bytes.fromhex(sha256(record_path)) + bytes.fromhex(record["source_id"])
                     + bytes.fromhex(record["profile_id"]))
    (output / "compiler-service-source.bin").write_bytes(configuration)
    configuration_hash = hashlib.sha256(configuration).hexdigest()
    (output / "compiler-service-source.sha256").write_text(configuration_hash + "\n")
    authority.update(schema=2, package_source={
        "kind": "rooted", "source_id": list(bytes.fromhex(record["source_id"])),
        "supported_profile_id": list(bytes.fromhex(record["profile_id"])),
        "launch_configuration_sha256": list(bytes.fromhex(configuration_hash)),
    })
    write_json(authority_path, authority)
    return authority_path


def _package_digest(value: str) -> str:
    if not isinstance(value, str) or re.fullmatch(r"[0-9a-f]{64}", value) is None or value == "0" * 64:
        raise ValueError("package source requires a nonzero lowercase SHA-256 identity")
    return value


def _private_package_directory(path: Path) -> Path:
    if not path.is_absolute() or path != path.resolve(strict=True):
        raise ValueError("package source owner directory must be canonical")
    info = path.stat()
    if not stat.S_ISDIR(info.st_mode) or info.st_uid != os.getuid() or info.st_mode & 0o077:
        raise ValueError("package source owner directory must be private to the current Unix owner")
    return path


def _private_package_record(path: Path) -> dict:
    info = path.lstat()
    if not stat.S_ISREG(info.st_mode) or info.st_uid != os.getuid() or info.st_mode & 0o077:
        raise ValueError("package source receipt must be a private regular owner file")
    return json.loads(path.read_text())


def _verify_package_source_record(args) -> tuple[dict, Path]:
    record_path = args.record.resolve(strict=True)
    if sha256(record_path) != _package_digest(args.record_sha256):
        raise ValueError("compiler package source record changed")
    record = json.loads(record_path.read_text())
    if (record.get("schema") != 2 or record.get("kind") != "compiler-service-package-source"
            or record.get("source_id") != _package_digest(args.source_id)
            or record.get("profile_id") != _package_digest(args.profile_id)
            or _package_source_id(record) != args.source_id):
        raise ValueError("compiler package source association mismatch")
    declaration = record.get("declaration")
    if declaration == {"kind": "declared-native-configuration"}:
        pass
    elif isinstance(declaration, dict) and declaration.get("kind") == "frozen-native-bundle":
        descriptor_path = Path(declaration["descriptor"])
        descriptor = verify(descriptor_path)
        if (descriptor.get("compiler_service_source") != {
                "record_path": str(record_path), "record_sha256": args.record_sha256,
                "source_id": args.source_id, "profile_id": args.profile_id,
                "launch_configuration_sha256": descriptor["environment"]["TIDEPOOL_COMPILER_SERVICE_SOURCE_CONFIG_SHA256"]}
                or descriptor["source_oid"] != declaration["source_oid"]
                or sha256(Path(descriptor["bundle_root"]) / "share/exomonad/native-build-contract.json") != declaration["build_contract_sha256"]):
            raise ValueError("frozen descriptor does not own the configured compiler package source")
    else:
        raise ValueError("unsupported compiler package source declaration")
    for path_key, seal_key in (("frontend_path", "frontend_sha256"), ("worker_path", "worker_sha256"),
                               ("provider_path", "provider_sha256"), ("profile_path", "profile_sha256")):
        if sha256(Path(record[path_key])) != record[seal_key]:
            raise ValueError(f"compiler package source input changed: {path_key}")
    tools = native_runtime_tools(Path(record["runtime_tools"]))
    if nix_metadata(tools, record["nix_closure"]["roots"]) != record["nix_closure"]:
        raise ValueError("compiler package source Nix closure changed")
    _package_environment(Path(record["ghc_libdir"]))
    return record, tools


def _package_root_present(item: dict) -> bool:
    target = Path(item["path"])
    try:
        info = target.lstat()
    except FileNotFoundError:
        return False
    if not stat.S_ISLNK(info.st_mode) or target.readlink() != Path(item["store_path"]):
        raise ValueError(f"package root is not the issued exact symlink: {target}")
    _package_nix_roots(Path(item["store_path"]))
    return True


def _settle_preboot_package_roots(state: dict, plan: Path) -> tuple[str, list[str], list[str]]:
    """Settle only the exact immutable attempt scope before a receipt is issued."""
    cleanup, publication = [], []
    try:
        directory = plan.parent / "gc-roots"
        try:
            _private_package_directory(directory)
        except FileNotFoundError:
            # Every planned root is observed independently below; this is only
            # the optional directory-sync obligation before first registration.
            directory = None
        present = [item for item in state["roots"] if _package_root_present(item)]
    except BaseException as error:
        cleanup.append(_package_failure(error))
    else:
        # Failed unlink or sync does not prevent independent safe settlement.
        for item in present:
            try:
                Path(item["path"]).unlink()
            except BaseException as error:
                cleanup.append(_package_failure(error))
        if directory is not None:
            try:
                _sync_directory(directory)
            except BaseException as error:
                cleanup.append(_package_failure(error))
    if cleanup:
        state.update(status="retained-unknown", cleanup_failure=cleanup)
    else:
        for item in state["roots"]:
            item["state"] = "preboot-released"
        state["status"] = "preboot-released"
    try:
        write_private_json(plan, state)
    except BaseException as error:
        publication.append(_package_failure(error))
    return state["status"].replace("-", "_"), cleanup, publication


def _package_failure(error: BaseException) -> str:
    """Bounded diagnostics retain the exact command and status of subprocess failures."""
    message = type(error).__name__ + ": " + str(error)
    if isinstance(error, subprocess.CalledProcessError):
        # Keep stderr independently budgeted even for closure-sized argv lists.
        message = type(error).__name__ + "; status=" + str(error.returncode)
        message += "; argv=" + repr(error.cmd)[:8192]
        stderr = error.stderr or b""
        if isinstance(stderr, bytes):
            stderr = stderr.decode("utf-8", errors="replace")
        message += "; stderr=" + stderr[:4096]
    return message[:16384]


def _retain_package_failure(args, error: BaseException) -> tuple[str, list[str]]:
    primary = _package_failure(error)
    path = args.owner_directory / "package-provider.failure.json"
    evidence = {"schema": 1, "kind": "compiler-service-provider-failure",
                "exception": type(error).__name__, "message": str(error)[:16384],
                "stderr_log": str(args.owner_directory / "package-provider.stderr")}
    if isinstance(error, (subprocess.CalledProcessError, subprocess.TimeoutExpired)):
        command = error.cmd
        evidence["argv"] = [str(item) for item in command] if isinstance(command, (list, tuple)) else command
        if isinstance(error, subprocess.CalledProcessError):
            evidence["returncode"] = error.returncode
        else:
            evidence["timeout_seconds"] = error.timeout
        stderr = error.stderr or b""
        if isinstance(stderr, bytes):
            stderr = stderr.decode("utf-8", errors="replace")
        evidence["stderr"] = stderr[:4096]
    try:
        write_private_json(path, evidence)
        return primary + "; diagnostics=" + str(path) + "; sha256=" + sha256(path), []
    except BaseException as publication_error:
        return primary, [_package_failure(publication_error)]


def _package_reference(path: Path) -> dict:
    return {"path": str(path), "sha256": list(bytes.fromhex(sha256(path)))}


def _package_attempt(args) -> tuple[dict, dict]:
    owner = _private_package_directory(args.owner_directory)
    path = args.attempt.absolute()
    if path != owner / "compiler-service-source.attempt.json" or sha256(path) != _package_digest(args.attempt_sha256):
        raise ValueError("compiler package acquisition attempt identity differs")
    attempt = _private_package_record(path)
    expected = {"schema": 1, "kind": "compiler-service-package-acquisition-attempt",
                "owner_directory": str(owner), "service_epoch": _package_digest(args.service_epoch),
                "source_id": _package_digest(args.source_id), "profile_id": _package_digest(args.profile_id),
                "source_record_sha256": _package_digest(args.record_sha256),
                "source_record": str(args.record)}
    if any(attempt.get(key) != value for key, value in expected.items()):
        raise ValueError("compiler package acquisition attempt association differs")
    _package_digest(attempt["attempt_id"])
    _package_digest(attempt["launch_configuration_sha256"])
    roots = attempt.get("roots")
    if not isinstance(roots, list) or not roots:
        raise ValueError("compiler package attempt lacks its exact root scope")
    for item in roots:
        value = item["store_path"]
        expected_path = owner / "package-source/gc-roots" / hashlib.sha256(value.encode()).hexdigest()
        if item != {"path": str(expected_path), "store_path": value}:
            raise ValueError("compiler package attempt has another root scope")
    if len({item["store_path"] for item in roots}) != len(roots):
        raise ValueError("compiler package attempt repeats a root")
    return attempt, _package_reference(path)


def acquire_compiler_service_source(args) -> bytes:
    """One bounded provider frame; mutable progress never supplies authority."""
    try:
        attempt, reference = _package_attempt(args)
    except BaseException as error:
        payload = _canonical_json({"status": "unknown", "attempt": None, "failure": _package_failure(error)})
        return b"TPSAO001" + struct.pack("<I", len(payload)) + payload
    root = args.owner_directory / "package-source"
    no_roots = False
    phase = {"mutation_started": False}
    try:
        try:
            root.lstat()
        except FileNotFoundError:
            no_roots = True
        else:
            raise ValueError("compiler package acquisition owner is already populated")
        receipt, publication = _acquire_compiler_service_source(args, attempt, phase)
        observation = {"status": "acquired", "attempt": reference,
                       "receipt": _package_reference(receipt),
                       "profile": {"path": attempt["profile_store_path"],
                                   "sha256": list(bytes.fromhex(attempt["profile_sha256"]))}, "publication": publication}
    except BaseException as error:
        settlement = getattr(error, "package_settlement", "no_roots_issued" if no_roots and not phase["mutation_started"] else "retained_unknown")
        primary, diagnostic_publication = _retain_package_failure(args, error)
        observation = {"status": "refused", "attempt": reference, "primary": primary,
                       "settlement": settlement,
                       "cleanup": getattr(error, "package_cleanup", []),
                       "publication": [*getattr(error, "package_publication", []), *diagnostic_publication]}
    payload = _canonical_json(observation)
    if len(payload) > 65536:
        raise ValueError("compiler package acquisition outcome exceeds 64 KiB")
    return b"TPSAO001" + struct.pack("<I", len(payload)) + payload


def _acquire_compiler_service_source(args, attempt: dict, phase: dict) -> tuple[Path, list[str]]:
    record, tools = _verify_package_source_record(args)
    epoch = _package_digest(args.service_epoch)
    owner = _private_package_directory(args.owner_directory)
    root = owner / "package-source"
    profile_store = record["profile_store_path"]
    roots = record["acquisition_roots"]
    if (attempt["roots"] != [{"path": str(root / "gc-roots" / hashlib.sha256(value.encode()).hexdigest()),
                              "store_path": value} for value in roots]
            or attempt["profile_store_path"] != profile_store
            or attempt["profile_sha256"] != record["profile_sha256"]):
        raise ValueError("compiler package source differs from its immutable attempt scope")
    phase["mutation_started"] = True
    root.mkdir(mode=0o700, exist_ok=False)
    _sync_directory(owner)
    planned = [{**item, "state": "planned"} for item in attempt["roots"]]
    state = {"schema": 2, "kind": "compiler-service-package-acquisition", "status": "acquiring",
             "service_epoch": epoch, "source_id": args.source_id, "profile_id": args.profile_id,
             "source_record_sha256": args.record_sha256, "attempt_sha256": args.attempt_sha256, "runtime_tools": str(tools),
             "provider_guard_store_path": record["provider_guard_store_path"],
             "roots": planned, "acquire_count": 1, "release_count": 0,
             "capture_bytes": record["capture_bytes"], "profile_declaration_write_bytes": record["profile_bytes"],
             "provider_profile_hash_passes": 1, "provider_profile_hash_bytes": record["profile_bytes"],
             "nix_profile_import_attempts": 0,
             "base_nar_serialized_bytes": record["nar_serialized_bytes"]}
    plan = root / "acquisition.json"
    # The durable plan precedes --add AND the first root registration. No failure
    # can turn a partially registered root set into an unowned ordinary miss.
    write_private_json(plan, state)
    receipt_started = False
    try:
        state["nix_profile_import_attempts"] = 1
        write_private_json(plan, state)
        added = _package_subprocess([str(tools / "bin/nix-store"), "--add-fixed", "sha256", record["profile_path"]],
                                    stdout_only=True, text=True, timeout=60).strip()
        if added != profile_store:
            raise ValueError("Nix-added immutable profile path differs from the declared profile")
        state["provider_profile_hash_passes"] += 1
        state["provider_profile_hash_bytes"] += record["profile_bytes"]
        if sha256(Path(added)) != record["profile_sha256"]:
            raise ValueError("Nix-added immutable profile differs from the declared profile")
        (root / "gc-roots").mkdir(mode=0o700)
        for item in planned:
            item["state"] = "registering"
            write_private_json(plan, state)
            _package_subprocess([str(tools / "bin/nix-store"), "--add-root", item["path"],
                                 "--indirect", "--realise", item["store_path"]],
                                check=True, capture_output=True, timeout=60)
            if not _package_root_present(item):
                raise ValueError("Nix registered another service package root")
            item["state"] = "registered"
            write_private_json(plan, state)
        verify_registered_gc_roots(tools, planned)
        closure = nix_metadata(tools, roots)
        state.update(status="acquired", nix_closure=closure,
                     nar_serialized_bytes=_package_nar_bytes(tools, closure["closure"]),
                     unique_store_objects=len(closure["closure"]), retained_root_count=len(roots),
                     immutable_profile_path=profile_store, immutable_profile_sha256=record["profile_sha256"])
        write_private_json(plan, state)
        receipt = root / "receipt.json"
        receipt_started = True
        try:
            write_private_json(receipt, state)
        except BaseException as publication_error:
            # Rename may have succeeded before directory fsync failed. A valid
            # acquired receipt can never be reclassified as a preboot attempt.
            try:
                visible = _private_package_record(receipt)
            except BaseException:
                raise publication_error
            if visible != state:
                raise publication_error
            return receipt, [_package_failure(publication_error)]
        return receipt, []
    except BaseException as error:
        state.update(status="retained-unknown", failure=_package_failure(error))
        if receipt_started:
            # A failed observation after receipt publication cannot establish
            # that no worker could ever use that receipt. Retain exact roots.
            settlement, cleanup, publication = "retained_unknown", [], [_package_failure(error)]
            try:
                write_private_json(plan, state)
            except BaseException as publication_error:
                publication.append(_package_failure(publication_error))
        else:
            settlement, cleanup, publication = _settle_preboot_package_roots(state, plan)
        error.package_settlement = settlement
        error.package_cleanup = cleanup
        error.package_publication = publication
        raise


def settle_compiler_service_attempt(args) -> Path:
    """Resume only the frozen partial scope after matching native retirement."""
    attempt, reference = _package_attempt(args)
    owner = args.owner_directory
    outcome_path = owner / "package-provider.stdout"
    if args.provider_outcome != outcome_path or sha256(outcome_path) != _package_digest(args.provider_outcome_sha256):
        raise ValueError("partial settlement provider outcome differs")
    with outcome_path.open("rb") as source:
        frame = source.read(65549)
    if len(frame) > 65548 or len(frame) < 12 or frame[:8] != b"TPSAO001" or struct.unpack("<I", frame[8:12])[0] != len(frame) - 12:
        raise ValueError("partial settlement requires a complete provider frame")
    outcome = json.loads(frame[12:])
    if (outcome.get("status") != "refused" or outcome.get("attempt") != reference
            or outcome.get("settlement") != "retained_unknown"):
        raise ValueError("partial settlement requires its exact retained provider refusal")
    complete_path = owner / "compiler-service-complete-retirement.json"
    if args.complete_retirement != complete_path:
        raise ValueError("partial settlement requires native retirement at its exact owner")
    complete = _private_package_record(complete_path)
    expected = {"schema": 2, "kind": "compiler-service-attempt-retirement", "complete": True,
                "attempt_sha256": args.attempt_sha256, "provider_outcome_sha256": args.provider_outcome_sha256,
                **{key: attempt[key] for key in ("owner_directory", "service_epoch", "source_id", "profile_id")}}
    if complete != expected:
        raise ValueError("partial settlement lacks the matching native retirement")
    receipt = owner / "package-source/receipt.json"
    try:
        receipt.lstat()
    except FileNotFoundError:
        pass
    else:
        # Receipt publication may have succeeded before its observer failed.
        # That case retains acquired custody and cannot use preboot settlement.
        raise ValueError("partial settlement refuses an issued or ambiguous acquired receipt")
    state = {"schema": 2, "kind": "compiler-service-attempt-settlement",
             "attempt_sha256": args.attempt_sha256, "complete_retirement_sha256": sha256(complete_path),
             "status": "retained-unknown", "roots": [{**item, "state": "planned"} for item in attempt["roots"]]}
    root = owner / "package-source"
    _private_package_directory(root)
    settlement = root / "attempt-settlement.json"
    status, cleanup, publication = _settle_preboot_package_roots(state, settlement)
    if status != "preboot_released" or cleanup or publication:
        raise ValueError("partial settlement incomplete: " + repr({"cleanup": cleanup, "publication": publication}))
    return settlement


def release_compiler_service_source(args) -> Path:
    receipt = args.receipt.absolute()
    _private_package_directory(receipt.parent)
    if sha256(receipt) != _package_digest(args.receipt_sha256):
        raise ValueError("compiler package source receipt changed")
    state = _private_package_record(receipt)
    complete_path = args.complete_retirement.absolute()
    if complete_path != receipt.parent.parent / "compiler-service-complete-retirement.json":
        raise ValueError("compiler package release requires the issued parent control record")
    _private_package_directory(complete_path.parent)
    complete = _private_package_record(complete_path)
    expected = {"schema": 1, "kind": "compiler-service-complete-retirement", "complete": True,
                "receipt_sha256": args.receipt_sha256,
                **{key: state[key] for key in ("service_epoch", "source_id", "profile_id")}}
    if (complete != expected or state.get("schema") != 2 or state.get("kind") != "compiler-service-package-acquisition"
            or state.get("status") != "acquired" or state.get("release_count") != 0):
        raise ValueError("compiler package release lacks the exact complete parent retirement")
    if receipt.name != "receipt.json" or receipt.parent.name != "package-source":
        raise ValueError("compiler package release receipt is outside its issued owner")
    settlement = receipt.parent / "release.json"
    prior = _private_package_record(settlement) if settlement.exists() else None
    if prior is not None:
        if any(prior.get(key) != state.get(key) for key in ("service_epoch", "source_id", "profile_id")) or prior.get("complete_retirement_sha256") != sha256(complete_path):
            raise ValueError("compiler package release progress belongs to another retirement")
        # Recovery supplies only progress for the sealed owner's exact roots.
        # Scope, guard, counters and measurements remain acquisition facts.
        if (prior.get("provider_guard_store_path") != state["provider_guard_store_path"]
                or [(item.get("path"), item.get("store_path")) for item in prior.get("roots", [])]
                != [(item["path"], item["store_path"]) for item in state["roots"]]):
            raise ValueError("compiler package release progress differs from its sealed acquisition plan")
        state["roots"] = [{**issued, "state": progress.get("state")}
                          for issued, progress in zip(state["roots"], prior["roots"])]
    roots = state["roots"]
    guard = state["provider_guard_store_path"]
    if sum(item["store_path"] == guard for item in roots) != 1:
        raise ValueError("compiler package release lacks its exact provider guard")
    guard_item = next(item for item in roots if item["store_path"] == guard)
    if guard_item["state"] != "registered" or not _package_root_present(guard_item):
        raise ValueError("compiler package release cannot confirm its exact retained root guard")
    for item in roots:
        target = receipt.parent / "gc-roots" / hashlib.sha256(item["store_path"].encode()).hexdigest()
        if item["path"] != str(target) or item["state"] not in ("registered", "releasing", "released"):
            raise ValueError("compiler package release root differs from the issued plan")
        present = _package_root_present(item)
        if item["state"] == "released" and present:
            raise ValueError("compiler package root reappeared after release")
        if item["state"] == "registered" and not present:
            raise ValueError("compiler package release cannot confirm exact retained root")
    result = {**state, "status": "releasing", "complete_retirement_sha256": sha256(complete_path)}
    write_private_json(settlement, result)
    try:
        for item in roots:
            if item["store_path"] == guard or item["state"] == "released":
                continue
            item["state"] = "releasing"
            write_private_json(settlement, result)
            if _package_root_present(item):
                Path(item["path"]).unlink()
            _sync_directory(Path(item["path"]).parent)
            item["state"] = "released"
            write_private_json(settlement, result)
        # The existing closed native parent owns final guard removal. Keeping the
        # Python object makes every provider retry possible until that transfer.
        result.update(status="package-settled-guard-held", package_release_count=1, release_count=0, retained_root_count=1)
        write_private_json(settlement, result)
    except BaseException as error:
        result.update(status="retained-unknown", failure=type(error).__name__ + ": " + str(error))
        try:
            write_private_json(settlement, result)
        except BaseException as publication_error:
            error.add_note("release progress publication failed: " + _package_failure(publication_error))
        raise
    return settlement

def catalog_source_inventory(root: Path) -> dict:
    """Retained source names are original evidence, so aliases are forbidden."""
    if root != root.resolve(strict=True):
        raise ValueError("catalog sources require their canonical original path")
    entries = inventory(root)
    if any(item["kind"] == "symlink" for item in entries.values()):
        raise ValueError("catalog sources must be regular files without aliases")
    return entries

def catalog_source_metadata(root: Path) -> dict:
    metadata = json.loads((root / CATALOG_SOURCE_METADATA).read_text())
    if (not isinstance(metadata, dict)
            or set(metadata) != {"schema", "kind", "components", "modules", "roots", "probe", "targets", "root_entry", "builtin_entries"}
            or metadata["schema"] != 2 or metadata["kind"] != "native-catalog-source-snapshot"
            or metadata["roots"] != CATALOG_SOURCE_ROOTS
            or metadata["probe"] != "TidepoolCatalog.hs" or metadata["targets"] != ["catalogSentinel"]
            or not isinstance(metadata["components"], list) or not metadata["components"]
            or any(not isinstance(component, str) or not component for component in metadata["components"])
            or metadata["components"] != sorted(set(metadata["components"]))
            or not isinstance(metadata["modules"], dict) or not metadata["modules"]):
        raise ValueError("invalid native catalog source metadata")
    for module, relative in metadata["modules"].items():
        if not isinstance(module, str) or re.fullmatch(r"[A-Z][A-Za-z0-9_]*(?:\.[A-Z][A-Za-z0-9_]*)*", module) is None:
            raise ValueError("invalid catalog module name")
        if not isinstance(relative, str):
            raise ValueError("invalid catalog module path")
        path = Path(relative)
        owners = [Path(relative_root) for relative_root in CATALOG_SOURCE_ROOTS.values()
                  if path.is_relative_to(relative_root)]
        module_path = Path(*module.split(".")).with_suffix(".hs")
        if (path.is_absolute() or len(owners) != 1
                or path.relative_to(owners[0]) != module_path
                or not (root / path).is_file()):
            raise ValueError(f"catalog module lacks its declared original source: {module}")
    for relative in CATALOG_SOURCE_ROOTS.values():
        if not (root / relative).is_dir():
            raise ValueError(f"missing catalog source role: {relative}")
    if (root / metadata["probe"]).read_text() != catalog_probe(metadata["modules"]):
        raise ValueError("catalog probe differs from its declared module cohort")
    if metadata["root_entry"] != root_entry_source_record(root):
        raise ValueError("root entry differs from its declared generated source bytes")
    if metadata["builtin_entries"] != builtin_entry_source_records(root):
        raise ValueError("built-in entries differ from their declared named source bytes")
    return metadata


def root_entry_source_record(root: Path) -> dict:
    return {"path": ROOT_ENTRY_SOURCE, "producer_target": ROOT_ENTRY_SOURCE_OWNER,
            "generator_source": ROOT_ENTRY_GENERATOR_SOURCE,
            "module": "TidepoolPreparedDriver",
            "entry": "Tidepool.Actors.Internal.ExomonadDriver.rootDriver",
            "effects": "Tidepool.Actors.Internal.ExomonadDriver.RootEffects",
            "sha256": sha256(root / ROOT_ENTRY_SOURCE)}

def builtin_entry_source_records(root: Path) -> dict:
    return {name: {"path": path, "producer_target": ROOT_ENTRY_SOURCE_OWNER,
                   "generator_source": ROOT_ENTRY_GENERATOR_SOURCE,
                   "module": Path(path).stem, "entry": "Tidepool.Actors.Workbench." + entry,
                   "effects": "Tidepool.Actors.Workbench.BuiltinDispatcherEffects",
                   "sha256": sha256(root / path)}
            for name, (path, entry) in BUILTIN_ENTRY_SOURCES.items()}

def catalog_probe(modules: dict) -> str:
    return ("module TidepoolCatalog where\n"
            + "".join(f"import {module} ()\n" for module in sorted(modules))
            + "catalogSentinel :: Int\ncatalogSentinel = 0\n")

def snapshot_catalog_sources(args) -> None:
    """Buck owns the source projection and generators; qualification owns bytes."""
    cohort = json.loads(args.cohort.read_text())
    if (not isinstance(cohort, dict) or set(cohort) != {"components", "modules"}
            or not isinstance(cohort["modules"], dict)):
        raise ValueError("invalid metadata-derived catalog cohort")
    root = args.output.absolute()
    root.mkdir(parents=True, exist_ok=False)
    for relative in ("lib", "actors"):
        shutil.copytree(args.sources / relative, root / relative, symlinks=False)
    shutil.copytree(args.jev_sources / "core", root / "jev/core", symlinks=False)
    (root / "effects").mkdir()
    for relative in cohort["modules"].values():
        if not isinstance(relative, str):
            raise ValueError("invalid catalog module source path")
        path = Path(relative)
        if path.is_absolute() or not path.parts or any(part in (".", "..") for part in path.parts):
            raise ValueError("invalid catalog module source path")
        if path.parts[0] == "effects":
            destination = root / path
            destination.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(args.effects.joinpath(*path.parts[1:]), destination)
    (root / "TidepoolCatalog.hs").write_text(catalog_probe(cohort["modules"]))
    shutil.copyfile(args.root_entry_source, root / ROOT_ENTRY_SOURCE)
    for name, (path, _) in BUILTIN_ENTRY_SOURCES.items():
        shutil.copyfile(getattr(args, name + "_entry_source"), root / path)
    write_json(root / CATALOG_SOURCE_METADATA, {
        "schema": 2, "kind": "native-catalog-source-snapshot", **cohort,
        "roots": CATALOG_SOURCE_ROOTS, "probe": "TidepoolCatalog.hs", "targets": ["catalogSentinel"],
        "root_entry": root_entry_source_record(root),
        "builtin_entries": builtin_entry_source_records(root),
    })
    # NAR identity ignores timestamps. Fixed names and modes make the original
    # retained path stable across actions and runs with the same complete bytes.
    for path in root.rglob("*"):
        path.chmod(0o755 if path.is_dir() else 0o644)
    catalog_source_metadata(root)
    catalog_source_inventory(root)

def retain_catalog_sources(args) -> Path:
    source = args.snapshot.resolve(strict=True)
    catalog_source_metadata(source)
    expected = catalog_source_inventory(source)
    destination = args.output.absolute()
    if destination != destination.resolve():
        raise ValueError("source retention requires a canonical output path")
    destination.mkdir(parents=True, exist_ok=False)
    tools = nix_path(args.runtime_tools)
    # The basename is fixed because it participates in the original store path.
    with tempfile.TemporaryDirectory(prefix="native-catalog-", dir=destination) as temporary:
        staged = Path(temporary) / "tidepool-catalog-sources"
        shutil.copytree(source, staged, symlinks=False)
        if catalog_source_inventory(staged) != expected:
            raise ValueError("catalog snapshot changed during retention")
        retained = Path(subprocess.check_output(
            [str(tools / "bin/nix-store"), "--add", str(staged)], text=True, timeout=60).strip())
    if retained != store_root(retained):
        raise ValueError("source retention did not return one original store root")
    subprocess.run([str(tools / "bin/nix-store"), "--verify-path", str(retained)],
                   check=True, capture_output=True, timeout=60)
    if catalog_source_inventory(retained) != expected:
        raise ValueError("retained source bytes differ from the declared snapshot")
    closure, gc_roots = pin_nix_closure(destination, tools, [retained])
    record = destination / RETAINED_CATALOG_SOURCES
    write_json(record, {
        "schema": 1, "kind": "native-catalog-source-retention", "original_root": str(retained),
        "inventory": expected, "inventory_sha256": digest_inventory(expected),
        "nix_closure": closure, "gc_roots": gc_roots,
    })
    verify_retained_catalog_sources(record, source, tools)
    return retained

def verify_retained_catalog_sources(record: Path, snapshot: Path, tools: Path, *, record_origin: Path | None = None,
                                    _registered_roots: _RegisteredGcRoots | None = None) -> Path:
    """Return the original compiler root only after current retention checks."""
    value = json.loads(record.read_text())
    if (not isinstance(value, dict)
            or set(value) != {"schema", "kind", "original_root", "inventory", "inventory_sha256", "nix_closure", "gc_roots"}
            or value["schema"] != 1 or value["kind"] != "native-catalog-source-retention"):
        raise ValueError("unsupported retained catalog sources")
    original = Path(value["original_root"])
    if original != store_root(original):
        raise ValueError("retained catalog root moved or aliases another path")
    catalog_source_metadata(original)
    snapshot = snapshot.resolve(strict=True)
    expected = catalog_source_inventory(snapshot)
    original_inventory = expected if snapshot == original else catalog_source_inventory(original)
    if (expected != value["inventory"] or digest_inventory(expected) != value["inventory_sha256"]
            or original_inventory != expected):
        raise ValueError("retained catalog sources differ from the declared action snapshot")
    executable = str(tools / "bin/nix-store")
    _package_subprocess([executable, "--verify-path", str(original)], check=True, capture_output=True, timeout=60)
    if value["nix_closure"] != nix_metadata(tools, [str(original)]):
        raise ValueError("retained catalog NAR registration changed")
    pins = value["gc_roots"]
    expected_pin = (record_origin or record).parent / "gc-roots" / hashlib.sha256(str(original).encode()).hexdigest()
    if (len(pins) != 1 or pins[0]["path"] != str(expected_pin)
            or pins[0]["store_path"] != str(original) or expected_pin.resolve(strict=True) != original):
        raise ValueError("retained catalog source GC root is missing or changed")
    verify_registered_gc_roots(tools, pins, _registered_roots)
    return original


class _RegisteredGcRoots:
    """One current collector observation shared only within a verification."""

    __slots__ = ("tools", "store_paths", "_pairs")

    def __init__(self, tools: Path, store_paths: list[str]):
        object.__setattr__(self, "tools", tools)
        object.__setattr__(self, "store_paths", frozenset(store_paths))
        object.__setattr__(self, "_pairs", None)

    def __setattr__(self, name, value):
        raise AttributeError("collector observations are immutable")

    @property
    def pairs(self) -> frozenset[tuple[str, ...]]:
        if self._pairs is None:
            registered = _package_subprocess(
                [str(self.tools / "bin/nix-store"), "--query", "--roots", *sorted(self.store_paths)],
                stdout_only=True, text=True, timeout=60).splitlines()
            object.__setattr__(self, "_pairs", frozenset(tuple(line.split(" -> ", 1)) for line in registered))
        return self._pairs


def verify_registered_gc_roots(tools: Path, pins: list[dict],
                               _registered_roots: _RegisteredGcRoots | None = None) -> None:
    """A symlink alone does not establish registration with the Nix collector."""
    expected = set()
    for pinned in pins:
        target = Path(pinned["path"])
        if not target.is_absolute():
            raise ValueError("deployment Nix GC root was removed or changed")
        try:
            present = _package_root_present(pinned)
        except ValueError as error:
            raise ValueError("deployment Nix GC root was removed or changed") from error
        if not present:
            raise FileNotFoundError(target)
        expected.add((str(target), pinned["store_path"]))
    if not expected:
        return
    store_paths = {store_path for _, store_path in expected}
    observation = _registered_roots or _RegisteredGcRoots(tools, sorted(store_paths))
    if (type(observation) is not _RegisteredGcRoots
            or observation.tools != tools or not store_paths <= observation.store_paths):
        raise ValueError("Nix GC root observation does not cover the selected tools and roots")
    if not expected <= observation.pairs:
        raise ValueError("deployment Nix GC root is not registered")

def native_catalog_selection(catalog: Path, original: Path) -> dict:
    value = json.loads(catalog.read_text())
    schema = value.get("schema") if isinstance(value, dict) else None
    if type(schema) is not int or schema != 5:
        raise ValueError(f"unsupported native catalog schema in {catalog}: expected 5, observed {schema!r}")
    return native_source_selection(value.get("source_selection"), original)


def native_source_selection(selection: dict, original: Path) -> dict:
    if (not isinstance(selection, dict)
            or set(selection) != {"snapshot_root", "roles", "source_files"}
            or selection["snapshot_root"] != str(original)
            or selection["roles"] != NATIVE_SOURCE_ROLES):
        raise ValueError("native catalog does not select the retained ordered source roles")
    files = selection["source_files"]
    expected = [{"path": path, "sha256": item["sha256"]}
                for path, item in sorted(catalog_source_inventory(original).items())
                if item["kind"] == "file" and path.endswith((".hs", ".hs-boot", ".lhs", ".lhs-boot"))]
    if (not isinstance(files, list)
            or any(not isinstance(item, dict) or set(item) != {"path", "sha256"}
                   or not isinstance(item["path"], str) or not isinstance(item["sha256"], str)
                   or re.fullmatch(r"[0-9a-f]{64}", item["sha256"]) is None for item in files)
            or files != expected):
        raise ValueError("native catalog source selection lacks the complete source manifest")
    return selection


def native_catalog_products(root: Path, build_record: str = NATIVE_CATALOG_BUILD) -> dict:
    entries = inventory(root, [build_record, "source-retention.json"])
    if any(item["kind"] == "symlink" for item in entries.values()):
        raise ValueError("native catalog products must be regular artifact bytes")
    return entries


def verify_native_catalog(root: Path, tools: Path, *, _registered_roots: _RegisteredGcRoots | None = None) -> dict:
    shared = root / "share/exomonad"
    contract = json.loads((shared / "native-build-contract.json").read_text())
    catalog = shared / "catalog/catalog.json"
    receipt = json.loads((shared / "catalog" / NATIVE_CATALOG_BUILD).read_text())
    if (not isinstance(receipt, dict)
            or set(receipt) != {"schema", "kind", "producer_target", "catalog_sha256", "source_selection", "source_inventory_sha256", "retention_record_origin", "product_inventory", "product_inventory_sha256"}
            or receipt["schema"] != 1 or receipt["kind"] != "native-catalog-build"
            or receipt["producer_target"] != "//tidepool/toolchain:tidepool-module-package"):
        raise ValueError("unsupported native catalog build evidence")
    record = shared / RETAINED_CATALOG_SOURCES.split("/")[-1]
    # Before freezing the action's original retention record is selected; after
    # freezing the bundle owns an independently registered collector root.
    if record.exists():
        origin = record
    else:
        record = shared / "catalog/source-retention.json"
        origin = Path(receipt["retention_record_origin"])
    retained = json.loads(record.read_text())
    original = Path(retained["original_root"])
    verify_retained_catalog_sources(record, original, tools, record_origin=origin,
                                    _registered_roots=_registered_roots)
    selection = native_catalog_selection(catalog, original)
    products = native_catalog_products(catalog.parent)
    products_digest = digest_inventory(products)
    if receipt["product_inventory"] != products or receipt["product_inventory_sha256"] != products_digest:
        raise ValueError("native catalog product inventory changed")
    expected = {"catalog_sha256": sha256(catalog), "source_selection": selection,
                "source_inventory_sha256": retained["inventory_sha256"],
                "product_inventory_sha256": products_digest}
    if contract.get("native_catalog") != expected or any(receipt.get(key) != value for key, value in expected.items()):
        raise ValueError("native catalog differs from the owning build source selection")
    return expected


def transfer_catalog_retention(root: Path, contract: dict, gc_roots: list[dict], tools: Path) -> None:
    original = Path(contract["native_catalog"]["source_selection"]["snapshot_root"])
    retention = json.loads((root / "share/exomonad/catalog/source-retention.json").read_text())
    retention["gc_roots"] = [item for item in gc_roots if item["store_path"] == str(original)]
    write_json(root / RETAINED_CATALOG_SOURCES, retention)
    verify_native_catalog(root, tools)


class CatalogProducerOperation(Enum):
    BUILD = "build"
    INSPECT = "inspect"
    ENTRY = "entry"


def catalog_compiler_environment(args, tools: Path) -> dict:
    service = args.compiler_service.resolve(strict=True)
    configuration = service / "compiler-service-source.bin"
    configuration_hash = sha256(configuration)
    if (service / "compiler-service-source.sha256").read_text() != configuration_hash + "\n":
        raise ValueError("declared compiler service configuration seal changed")
    return {
        "TIDEPOOL_EXTRACT": str(args.frontend.resolve(strict=True)),
        "TIDEPOOL_EXTRACT_WORKER": str(args.worker.resolve(strict=True)),
        "TIDEPOOL_COMPILER_DEPLOYMENT": str((service / "compiler-deployment.json").resolve(strict=True)),
        "TIDEPOOL_COMPILER_SERVICE_SOURCE_CONFIG": str(configuration),
        "TIDEPOOL_COMPILER_SERVICE_SOURCE_CONFIG_SHA256": configuration_hash,
        "TIDEPOOL_GHC_LIBDIR": str(nix_path(args.ghc_libdir)),
        "PATH": str(tools / "bin"),
    }


def _owned_service_report_codec():
    # The source runner and frozen runner package this exact companion module.
    # Provider acquisition does not load report code from its memfd directory.
    path = Path(__file__).with_name("owned_service_report.py")
    spec = importlib.util.spec_from_file_location("tidepool_owned_service_report", path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def validate_owned_service_report(report: dict, owner: Path) -> dict:
    return _owned_service_report_codec().validate_owned_service_report(report, owner)


def read_owned_service_report(owner: Path) -> dict:
    return _owned_service_report_codec().read_owned_service_report(owner)


def catalog_compiler_settlement(compiler_root: Path, return_code: int | None) -> dict:
    """Only the process owner's schema-2 observation can confirm settlement."""
    try:
        report = read_owned_service_report(compiler_root)
    except (OSError, ValueError, KeyError) as error:
        return {"status": "unconfirmed", "producer_exit_code": None,
                "invocation_result_consistent": None, "owned_service_error": str(error)}
    code = report["action"]["exit_code"]
    return {"status": "confirmed" if report["complete"] else "unconfirmed",
            "producer_exit_code": code, "invocation_result_consistent": (code == return_code
                if code is not None and return_code is not None else None), "owned_service": report}


def invoke_retained_catalog_producer(args, operation: CatalogProducerOperation) -> Path:
    """One source/retention/compiler boundary for production and inspection."""
    if operation is CatalogProducerOperation.INSPECT and not 600 <= args.timeout <= 1800:
        raise ValueError("inspection timeout must be between 600 and 1800 seconds")
    tools = nix_path(args.runtime_tools)
    original = verify_retained_catalog_sources(args.retention_record, args.snapshot, tools,
                                                record_origin=args.retention_record_origin)
    if args.source_root != original or catalog_source_inventory(args.declared_source_root.resolve(strict=True)) != catalog_source_inventory(original):
        raise ValueError("configured catalog root differs from the complete declared source snapshot")
    output = args.output.absolute()
    if output != output.resolve() or output.exists():
        raise ValueError("native catalog requires an absent canonical action output")
    declared_environment = catalog_compiler_environment(args, tools)
    environment = execution_environment({"environment": declared_environment})
    entry_source = BUILTIN_ENTRY_SOURCES[args.entry_name][0] if getattr(args, "entry_name", None) else ROOT_ENTRY_SOURCE
    probe, target = ((entry_source, "__prepared")
                     if operation is CatalogProducerOperation.ENTRY else ("TidepoolCatalog.hs", "catalogSentinel"))
    producer_command = [str(args.producer.resolve(strict=True)), operation.value, "--source", str(original / probe),
               "--target", target, "--source-root", str(original), "--output-root", str(output)]
    invocation_root = getattr(args, "invocation_output", None) or output.with_name(output.name + ".invocation")
    invocation_root = invocation_root.absolute()
    if (invocation_root != invocation_root.resolve() or invocation_root.exists()
            or invocation_root == output or invocation_root.is_relative_to(output)
            or output.is_relative_to(invocation_root)):
        raise ValueError("native catalog requires separate absent canonical invocation evidence")
    compiler_root = invocation_root / "compiler"
    command = [declared_environment["TIDEPOOL_EXTRACT"], "--owned-daemon-run", str(compiler_root),
               "--workers", "1", "--foreground-jobs", "1", "--preparation-jobs", "1", "--", *producer_command]
    primary = None
    secondary = []
    retention_error = None
    return_code = None
    started = time.monotonic_ns()
    invocation = {
        "schema": 2, "kind": "native-catalog-producer", "operation": operation.value,
        "command": command, "declared_environment": declared_environment,
        "unset_environment": UNSET_ENVIRONMENT, "output_root": str(output),
        "retention_record": str(args.retention_record),
        "retention_record_origin": str(args.retention_record_origin),
        "source_inventory_sha256": json.loads(args.retention_record.read_text())["inventory_sha256"],
        "catalog_qualified": False, "completed": False,
        "compiler_settlement": {"status": "unconfirmed"},
    }
    timeout = args.timeout if operation is CatalogProducerOperation.INSPECT else None
    invocation_root.mkdir(parents=True, exist_ok=False, mode=0o700)
    invocation.update(timeout_seconds=timeout, cwd=str(invocation_root), stdout=str(invocation_root / "stdout.log"),
                      stderr=str(invocation_root / "stderr.log"))
    write_json(invocation_root / "invocation.json", invocation)
    try:
        # The frontend owns service retirement. A forced stop may leave its
        # package roots retained; only its complete records confirm settlement.
        with (invocation_root / "stdout.log").open("wb") as stdout, (invocation_root / "stderr.log").open("wb") as stderr:
            result = subprocess.run(command, env=environment, check=False,
                                    stdout=stdout, stderr=stderr, timeout=timeout, cwd=invocation_root)
        return_code = result.returncode
        if return_code != 0:
            primary = subprocess.CalledProcessError(return_code, command)
    except BaseException as error:
        primary = error
    finally:
        settlement = catalog_compiler_settlement(compiler_root, return_code)
        if settlement["status"] != "confirmed":
            secondary.append(ValueError(f"native catalog compiler settlement unconfirmed; retained evidence: {compiler_root}"))
        if primary is None and settlement["invocation_result_consistent"] is not True:
            secondary.append(ValueError(f"native catalog producer outcome unavailable or inconsistent; retained evidence: {compiler_root}"))
        # A refusal or timeout does not waive custody of the consumed originals.
        try:
            verify_retained_catalog_sources(args.retention_record, args.snapshot, tools,
                                           record_origin=args.retention_record_origin)
        except BaseException as error:
            retention_error = error
            error.add_note("catalog source retention recheck failed")
            secondary.append(error)
        try:
            write_json(invocation_root / "outcome.json", {
                    **invocation, "invocation_exit_code": return_code,
                    "producer_exit_code": settlement["producer_exit_code"],
                    "invocation_result_consistent": settlement["invocation_result_consistent"],
                    "timed_out": isinstance(primary, subprocess.TimeoutExpired),
                    "invocation_error": str(primary) if primary is not None else None,
                    "retention_recheck": {"passed": retention_error is None,
                                          "error": str(retention_error) if retention_error is not None else None},
                    "compiler_settlement": settlement,
                    "completed": primary is None and not secondary,
                    "elapsed_ns": time.monotonic_ns() - started,
                })
        except BaseException as error:
            error.add_note("catalog invocation outcome publication failed")
            secondary.append(error)
    if primary is not None:
        primary.add_note(f"catalog invocation diagnostics: {invocation_root}")
        if secondary:
            if primary.__cause__ is not None:
                secondary.insert(0, primary.__cause__)
            raise primary from BaseExceptionGroup("catalog invocation secondary failures", secondary)
        raise primary
    if secondary:
        first, *later = secondary
        if later:
            if first.__cause__ is not None:
                later.insert(0, first.__cause__)
            raise first from BaseExceptionGroup("catalog invocation secondary failures", later)
        raise first
    return original


def inspect_native_catalog(args) -> Path:
    invoke_retained_catalog_producer(args, CatalogProducerOperation.INSPECT)
    return (getattr(args, "invocation_output", None) or args.output.with_name(args.output.name + ".invocation")).absolute()


def build_native_catalog(args) -> None:
    original = invoke_retained_catalog_producer(args, CatalogProducerOperation.BUILD)
    output = args.output.absolute()
    selection = native_catalog_selection(output / "catalog.json", original)
    retained = json.loads(args.retention_record.read_text())
    shutil.copy2(args.retention_record, output / "source-retention.json")
    products = native_catalog_products(output)
    write_json(output / NATIVE_CATALOG_BUILD, {
        "schema": 1, "kind": "native-catalog-build",
        "producer_target": "//tidepool/toolchain:tidepool-module-package",
        "catalog_sha256": sha256(output / "catalog.json"), "source_selection": selection,
        "source_inventory_sha256": retained["inventory_sha256"],
        "retention_record_origin": str(args.retention_record_origin),
        "product_inventory": products, "product_inventory_sha256": digest_inventory(products),
    })


def root_entry_selection(entry: Path, original: Path, source_name: str = ROOT_ENTRY_SOURCE) -> dict:
    manifest = json.loads(entry.read_text())
    if (not isinstance(manifest, dict)
            or manifest.get("schema") != PRODUCTION_ENTRY_SCHEMA or manifest.get("purpose") != "original_source"
            or manifest.get("target") != "__prepared"
            or manifest.get("source") != str(original / source_name)):
        raise ValueError("root entry does not retain the declared original settled driver")
    if "dependencies" not in manifest or manifest["dependencies"] is not None:
        raise ValueError("native root entry requires explicit standalone dependency ownership")
    sources = manifest.get("sources")
    if not isinstance(sources, dict) or set(sources) != {"kind", "selection"} or sources["kind"] != "native_catalog":
        raise ValueError("root entry requires the retained native source selection")
    return native_source_selection(sources["selection"], original)


def build_native_root_entry(args) -> None:
    original = invoke_retained_catalog_producer(args, CatalogProducerOperation.ENTRY)
    output = args.output.absolute()
    source_name = BUILTIN_ENTRY_SOURCES[args.entry_name][0] if getattr(args, "entry_name", None) else ROOT_ENTRY_SOURCE
    selection = root_entry_selection(output / "entry.json", original, source_name)
    retained = json.loads(args.retention_record.read_text())
    shutil.copy2(args.retention_record, output / "source-retention.json")
    products = native_catalog_products(output, NATIVE_ROOT_ENTRY_BUILD)
    write_json(output / NATIVE_ROOT_ENTRY_BUILD, {
        "schema": 1, "kind": "native-root-entry-build",
        "producer_target": "//tidepool/toolchain:tidepool-module-package",
        "manifest_sha256": sha256(output / "entry.json"), "source_selection": selection,
        "source_inventory_sha256": retained["inventory_sha256"],
        "product_inventory": products, "product_inventory_sha256": digest_inventory(products),
    })


def verify_native_root_entry(root: Path, catalog: dict, entry_name: str | None = None) -> dict:
    directory = root / ("share/exomonad/builtin-entries/" + entry_name if entry_name else "share/exomonad/root-entry")
    receipt = json.loads((directory / NATIVE_ROOT_ENTRY_BUILD).read_text())
    source_name = BUILTIN_ENTRY_SOURCES[entry_name][0] if entry_name else ROOT_ENTRY_SOURCE
    selection = root_entry_selection(directory / "entry.json", Path(catalog["source_selection"]["snapshot_root"]), source_name)
    products = native_catalog_products(directory, NATIVE_ROOT_ENTRY_BUILD)
    expected = {"manifest_sha256": sha256(directory / "entry.json"), "source_selection": selection,
                "source_inventory_sha256": catalog["source_inventory_sha256"],
                "product_inventory_sha256": digest_inventory(products)}
    if (not isinstance(receipt, dict)
            or set(receipt) != {"schema", "kind", "producer_target", "manifest_sha256", "source_selection", "source_inventory_sha256", "product_inventory", "product_inventory_sha256"}
            or receipt["schema"] != 1 or receipt["kind"] != "native-root-entry-build"
            or receipt["producer_target"] != "//tidepool/toolchain:tidepool-module-package"
            or receipt["product_inventory"] != products
            or any(receipt.get(key) != value for key, value in expected.items())
            or selection != catalog["source_selection"]):
        raise ValueError("prepared root entry differs from the complete retained source and artifact selection")
    contract = json.loads((root / "share/exomonad/native-build-contract.json").read_text())
    selected = contract.get("native_builtin_entries", {}).get(entry_name) if entry_name else contract.get("native_root_entry")
    if contract.get("startup_mode") != "prepared" or selected != expected:
        raise ValueError("prepared root entry differs from the owning build contract")
    return expected

def verify_native_builtin_entries(root: Path, catalog: dict) -> dict:
    contract = json.loads((root / "share/exomonad/native-build-contract.json").read_text())
    if set(contract.get("native_builtin_entries", {})) != set(BUILTIN_ENTRY_SOURCES):
        raise ValueError("prepared bundle must select both standard built-in installer policies")
    return {name: verify_native_root_entry(root, catalog, name) for name in BUILTIN_ENTRY_SOURCES}


def declared_haskell_sources(source: Path, bundle: Path, original_sources: Path | None = None,
                             generated_source: dict | None = None) -> dict:
    tracked = subprocess.check_output([
        "git", "-C", str(source), "ls-files", "-z", "--",
        "bridge/haskell/lib", "bridge/haskell/actors",
    ]).decode().split("\0")
    evidence = {}
    if original_sources is not None:
        declared = catalog_source_metadata(original_sources)["root_entry"]
        if generated_source != declared:
            raise ValueError("generated root source is absent from the owning native build contract")
    for relative, packaged in (("bridge/haskell/lib", "stdlib"), ("bridge/haskell/actors", "actors")):
        expected = {
            Path(path).relative_to(relative).as_posix(): sha256(source / path)
            for path in tracked if path.startswith(relative + "/") and path.endswith(".hs")
            and "/Prelude_cbor/" not in path
        }
        actual_root = (original_sources / Path(relative).name if original_sources is not None
                       else bundle / "share/exomonad" / packaged)
        actual = {path.relative_to(actual_root).as_posix(): sha256(path)
                  for path in actual_root.rglob("*") if path.is_file()}
        if not expected or actual != expected:
            raise ValueError(f"bundle {packaged} does not contain exactly the tracked declared Haskell source bytes")
        evidence[packaged] = expected
    return evidence

def verify_build_contract(source: Path, bundle: Path, contract: dict, expected_profile: str) -> None:
    if contract["profile"] != expected_profile:
        raise ValueError("native bundle profile differs from the requested qualification profile")
    inputs = contract["source_inputs"]
    if not inputs or digest_inventory(inputs) != contract["source_inputs_sha256"]:
        raise ValueError("native build source manifest is missing or has an invalid digest")
    tracked = set(subprocess.check_output([
        "git", "-C", str(source), "ls-files", "-z", "--recurse-submodules",
    ]).decode().split("\0"))
    for relative, expected in inputs.items():
        path = Path(relative)
        if path.is_absolute() or ".." in path.parts or relative not in tracked:
            raise ValueError(f"native build input is not tracked in the recorded source: {relative}")
        if sha256(source / relative) != expected:
            raise ValueError(f"native bundle was built from different source bytes: {relative}")
    generated = contract.get("generated_root_source")
    if contract["startup_mode"] == "prepared":
        if (not isinstance(generated, dict) or generated.get("producer_target") != ROOT_ENTRY_SOURCE_OWNER
                or generated.get("generator_source") != ROOT_ENTRY_GENERATOR_SOURCE
                or ROOT_ENTRY_GENERATOR_SOURCE not in inputs):
            raise ValueError("prepared root source lacks its declared generator build input")
        original = Path(contract["native_catalog"]["source_selection"]["snapshot_root"])
        if contract.get("generated_builtin_sources") != catalog_source_metadata(original)["builtin_entries"]:
            raise ValueError("prepared built-in sources differ from their declared named snapshot")
    elif generated is not None:
        raise ValueError("unprepared bundle cannot declare a generated prepared root source")
    verify_artifact_contract(bundle, contract)

def verify_artifact_contract(bundle: Path, contract: dict, observed_inventory: dict | None = None) -> None:
    if set(contract["artifacts"]) != set(ARTIFACT_TARGETS):
        raise ValueError("native build contract does not own every qualified executable")
    for relative, target in ARTIFACT_TARGETS.items():
        artifact = contract["artifacts"][relative]
        actual = (sha256(bundle / relative) if observed_inventory is None
                  else observed_inventory.get(relative, {}).get("sha256"))
        if artifact["target"] != target or artifact["sha256"] != actual:
            raise ValueError(f"mixed native build artifact: {relative}")
    driver_inventory = None
    if observed_inventory is not None:
        prefix = BROWSER_DRIVER_ROOT + "/"
        driver_inventory = {path[len(prefix):]: item for path, item in observed_inventory.items()
                            if path.startswith(prefix)}
    verify_browser_driver(bundle / BROWSER_DRIVER_ROOT, contract, driver_inventory)
    verify_harness_performance_roster(bundle, contract, observed_inventory)
    verify_recipe_workspace(bundle, contract, observed_inventory)


HARNESS_PERFORMANCE_ROSTER_SOURCE = "exomonad/host/src/actor_host/fixtures/three_actor_workload_roster.json"
HARNESS_PERFORMANCE_ROSTER_RESOURCE = "share/exomonad/three-actor-workload-roster.json"


def copy_harness_performance_roster(source_inputs: Path, bundle: Path) -> None:
    """Retain the reporter's exact declared source asset, outside Haskell fixtures."""
    source = source_inputs / HARNESS_PERFORMANCE_ROSTER_SOURCE
    if not source.is_file():
        raise ValueError("native source snapshot lacks the Harness performance roster")
    expected = sha256(source)
    destination = bundle / HARNESS_PERFORMANCE_ROSTER_RESOURCE
    destination.parent.mkdir(parents=True, exist_ok=True)
    shutil.copy2(source, destination)
    if sha256(destination) != expected:
        raise ValueError("Harness performance roster changed during assembly")


def verify_harness_performance_roster(bundle: Path, contract: dict, observed_inventory: dict | None = None) -> None:
    expected = contract["source_inputs"].get(HARNESS_PERFORMANCE_ROSTER_SOURCE)
    path = bundle / HARNESS_PERFORMANCE_ROSTER_RESOURCE
    if observed_inventory is None:
        actual = {"kind": "file", "sha256": sha256(path)} if path.is_file() and not path.is_symlink() else {}
    else:
        actual = observed_inventory.get(HARNESS_PERFORMANCE_ROSTER_RESOURCE, {})
    if expected is None or actual.get("kind") != "file" or actual.get("sha256") != expected:
        raise ValueError("Harness performance roster differs from its declared source")


def browser_driver_record(driver: Path, source_inputs: dict, files: dict | None = None) -> dict:
    """Bind the declared driver action to its authored and locked npm inputs."""
    files = inventory(driver) if files is None else files
    for relative, source in BROWSER_DRIVER_SOURCES.items():
        expected = source_inputs.get(source)
        if expected is None or files.get(relative, {}).get("sha256") != expected:
            raise ValueError(f"browser driver differs from its declared source: {source}")
    if files.get("node_modules", {}).get("kind") != "directory":
        raise ValueError("browser driver lacks its declared npm dependencies")
    return {"target": BROWSER_DRIVER_TARGET,
            "inventory_sha256": digest_inventory(files)}


def verify_browser_driver(driver: Path, contract: dict, files: dict | None = None) -> None:
    expected = contract.get("browser_driver")
    if not isinstance(expected, dict) or expected.get("target") != BROWSER_DRIVER_TARGET:
        raise ValueError("native build contract lacks its declared browser driver")
    if browser_driver_record(driver, contract["source_inputs"], files) != expected:
        raise ValueError("browser driver differs from its owning build artifact")

TEST_FIXTURE_MANIFEST = "build/test-fixtures.json"
TEST_FIXTURE_ROOT = "share/exomonad/test-fixtures"
RECIPE_WORKSPACE_SOURCE = "exomonad/examples/workspace"
RECIPE_WORKSPACE_ROOT = "share/exomonad/recipe-workspace"
RECIPE_WORKSPACE_TARGET = "//exomonad/examples/workspace:facade_test_sources"


def recipe_workspace_files(source_inputs: dict) -> dict:
    """Select the authored package from the existing native source snapshot."""
    prefix = RECIPE_WORKSPACE_SOURCE + "/"
    files = {name[len(prefix):]: digest for name, digest in source_inputs.items()
             if name.startswith(prefix) and (name[len(prefix):].startswith(".exomonad/")
                                             or name[len(prefix):] in ("flake.nix", "flake.lock"))}
    if not {"flake.nix", "flake.lock", ".exomonad/AgentSpec.hs"}.issubset(files):
        raise ValueError("native source snapshot lacks the complete recipe workspace package")
    return files


def verify_recipe_workspace(bundle: Path, contract: dict, observed_inventory: dict | None = None) -> None:
    if contract.get("recipe_workspace") != {"target": RECIPE_WORKSPACE_TARGET}:
        raise ValueError("native build contract lacks its declared recipe workspace")
    expected = recipe_workspace_files(contract["source_inputs"])
    workspace = bundle / RECIPE_WORKSPACE_ROOT
    if workspace.is_symlink() or not workspace.is_dir():
        raise ValueError("recipe workspace is missing or aliased")
    if observed_inventory is None:
        files = inventory(workspace)
    else:
        prefix = RECIPE_WORKSPACE_ROOT + "/"
        files = {name[len(prefix):]: item for name, item in observed_inventory.items()
                 if name.startswith(prefix)}
    if (any(item["kind"] not in ("file", "directory") for item in files.values())
            or {name: item["sha256"] for name, item in files.items() if item["kind"] == "file"} != expected):
        raise ValueError("recipe workspace differs from the native build source snapshot")


def copy_recipe_workspace(source_inputs: dict, resource: Path, bundle: Path) -> dict:
    # Buck may expose declared source files through symlinks. Dereference them
    # into the bundle, then require exactly the source owner's package bytes.
    record = {"target": RECIPE_WORKSPACE_TARGET}
    recipe_workspace_files(source_inputs)
    shutil.copytree(resource, bundle / RECIPE_WORKSPACE_ROOT, symlinks=False)
    verify_recipe_workspace(bundle, {"source_inputs": source_inputs, "recipe_workspace": record})
    return record

def read_fixture_manifest(path: Path) -> dict:
    manifest = json.loads(path.read_text())
    if (not isinstance(manifest, dict) or set(manifest) != {"schema", "kind", "files"}
            or manifest["schema"] != 1 or manifest["kind"] != "haskell-test-fixtures"
            or not isinstance(manifest["files"], list) or not manifest["files"]
            or any(not isinstance(name, str) for name in manifest["files"])
            or manifest["files"] != sorted(set(manifest["files"]))):
        raise ValueError("invalid Haskell test fixture manifest")
    for relative in manifest["files"]:
        path = PurePosixPath(relative)
        if (not relative or "\\" in relative or path.is_absolute() or not path.parts
                or path.as_posix() != relative or any(part in (".", "..") for part in path.parts)
                or not relative.endswith(".hs")):
            raise ValueError(f"fixture is not a repository-relative Haskell source: {relative}")
    return manifest

def fixture_manifest(source: Path) -> tuple[dict, dict[str, str]]:
    """Validate the tracked source roster and hash its current file bytes."""
    source = source.resolve(strict=True)
    if not source.is_dir():
        raise ValueError("fixture source root must be a directory")
    manifest_path = source / TEST_FIXTURE_MANIFEST
    if manifest_path.is_symlink() or not manifest_path.is_file():
        raise ValueError("fixture manifest must be a regular source file")
    manifest = read_fixture_manifest(manifest_path)
    tracked = set(subprocess.check_output([
        "git", "-C", str(source), "ls-files", "-z", "--recurse-submodules",
    ]).decode().split("\0"))
    submodules = []
    for row in subprocess.check_output(["git", "-C", str(source), "submodule", "status", "--recursive"], text=True).splitlines():
        if row[:1] != " ":
            continue
        revision, relative = row[1:].split()[:2]
        submodules.append((Path(relative), revision))
    hashes = {}
    for relative in manifest["files"]:
        path = PurePosixPath(relative)
        if (not relative or "\\" in relative or path.is_absolute() or not path.parts
                or path.as_posix() != relative or any(part in (".", "..") for part in path.parts)
                or not relative.endswith(".hs")):
            raise ValueError(f"fixture is not a repository-relative Haskell source: {relative}")
        selected = source / path
        is_tracked = relative in tracked
        if not is_tracked:
            owners = [(submodule, revision) for submodule, revision in submodules
                      if path.is_relative_to(submodule)]
            if owners:
                submodule, _ = max(owners, key=lambda item: len(item[0].parts))
                inner = path.relative_to(submodule).as_posix()
                owner = source / submodule
                submodule_tracked = set(subprocess.check_output([
                    "git", "-C", str(owner), "ls-files", "-z",
                ]).decode().split("\0"))
                is_tracked = inner in submodule_tracked
        if not is_tracked:
            raise ValueError(f"fixture is not tracked by the recorded source or an initialized submodule: {relative}")
        component = source
        symlinked = False
        for part in path.parts:
            component = component / part
            symlinked = symlinked or component.is_symlink()
        if (not selected.is_file() or not selected.resolve(strict=True).is_relative_to(source)
                or symlinked):
            raise ValueError(f"fixture source is missing or aliased: {relative}")
        hashes[relative] = sha256(selected)
    if TEST_FIXTURE_MANIFEST not in tracked or (source / TEST_FIXTURE_MANIFEST).is_symlink():
        raise ValueError("fixture manifest must be tracked source")
    return manifest, hashes

def copy_test_fixtures(source_inputs: Path, manifest_path: Path, fixture_root: Path, shared: Path) -> dict:
    """Admit declared resource bytes only when they match the native source snapshot."""
    manifest = read_fixture_manifest(manifest_path)
    expected_manifest_hash = source_inputs / TEST_FIXTURE_MANIFEST
    if not expected_manifest_hash.is_file() or sha256(expected_manifest_hash) != sha256(manifest_path):
        raise ValueError("fixture manifest differs from the declared native source snapshot")
    fixture_root = fixture_root.resolve(strict=True)
    if not fixture_root.is_dir():
        raise ValueError("declared fixture resource is not a directory")
    files = {}
    for relative in manifest["files"]:
        path = PurePosixPath(relative)
        selected = fixture_root.joinpath(*path.parts)
        source = source_inputs.joinpath(*path.parts)
        if not selected.is_file() or not source.is_file():
            raise ValueError(f"declared fixture is absent from runtime resources or source snapshot: {relative}")
        files[relative] = sha256(selected)
        if files[relative] != sha256(source):
            raise ValueError(f"runtime fixture differs from native source snapshot: {relative}")
    actual = set()
    for current, directories, names in os.walk(fixture_root, followlinks=False):
        current_path = Path(current)
        if any((current_path / name).is_symlink() for name in directories):
            raise ValueError("runtime fixture tree contains a directory alias")
        actual.update((current_path / name).relative_to(fixture_root).as_posix()
                      for name in names if (current_path / name).is_file())
    if actual != set(files):
        raise ValueError("runtime fixture tree differs from its manifest")
    destination = shared / "test-fixtures"
    shutil.copytree(fixture_root, destination, symlinks=False)
    shutil.copyfile(manifest_path, shared / "test-fixtures.json")
    bundled_files = {path.relative_to(destination).as_posix(): sha256(path)
                     for path in destination.rglob("*") if path.is_file()}
    if bundled_files != files:
        raise ValueError("assembled fixture bytes changed while copying into the native bundle")
    return {"manifest": manifest, "manifest_sha256": sha256(shared / "test-fixtures.json"),
            "source_manifest_sha256": sha256(expected_manifest_hash), "files": bundled_files}

def freeze_test_fixtures(source: Path, root: Path) -> dict:
    """Bind the already assembled resource tree to the clean recorded source."""
    manifest, source_files = fixture_manifest(source)
    manifest_path = root / "share/exomonad/test-fixtures.json"
    if not manifest_path.is_file() or manifest_path.is_symlink():
        raise ValueError("native bundle lacks its declared fixture manifest")
    if manifest != read_fixture_manifest(manifest_path) or sha256(manifest_path) != sha256(source / TEST_FIXTURE_MANIFEST):
        raise ValueError("native bundle fixture manifest differs from recorded source")
    fixture_root = root / TEST_FIXTURE_ROOT
    if fixture_root.is_symlink() or not fixture_root.is_dir():
        raise ValueError("native bundle fixture root is missing or aliased")
    bundled_files = {path.relative_to(fixture_root).as_posix(): sha256(path)
                     for path in fixture_root.rglob("*") if path.is_file()}
    if bundled_files != source_files:
        raise ValueError("native bundle fixture bytes differ from the clean recorded source")
    record = {"manifest": manifest, "manifest_sha256": sha256(manifest_path),
              "source_manifest_sha256": sha256(manifest_path), "files": bundled_files}
    verify_frozen_test_fixtures(root, record)
    return record

def verify_frozen_test_fixtures(root: Path, record: dict) -> None:
    shared = root / "share/exomonad"
    manifest_path = root / "share/exomonad/test-fixtures.json"
    fixture_root = root / TEST_FIXTURE_ROOT
    if (not (root / "share").is_dir() or (root / "share").is_symlink()
            or not shared.is_dir() or shared.is_symlink()
            or manifest_path.is_symlink() or not manifest_path.is_file()):
        raise ValueError("frozen fixture manifest path is missing or aliased")
    if fixture_root.is_symlink() or not fixture_root.is_dir():
        raise ValueError("frozen test fixture root is missing or aliased")
    manifest = json.loads(manifest_path.read_text())
    if manifest != record.get("manifest") or sha256(manifest_path) != record.get("manifest_sha256"):
        raise ValueError("frozen fixture manifest changed")
    if manifest != {"schema": 1, "kind": "haskell-test-fixtures", "files": sorted(record.get("files", {}))}:
        raise ValueError("frozen fixture inventory differs from its manifest")
    actual = {path.relative_to(fixture_root).as_posix(): sha256(path)
              for path in fixture_root.rglob("*") if path.is_file()}
    if actual != record.get("files"):
        raise ValueError("frozen test fixture bytes or file inventory changed")
    if any(path.is_symlink() for path in fixture_root.rglob("*")):
        raise ValueError("frozen test fixtures cannot contain aliases")

def verify_fixture_source_contract(record: dict, contract: dict) -> None:
    files = record.get("files")
    manifest = record.get("manifest")
    source_inputs = contract.get("source_inputs")
    if (contract.get("test_fixtures") != record
            or not isinstance(files, dict) or not isinstance(manifest, dict)
            or not isinstance(source_inputs, dict)
            or source_inputs.get(TEST_FIXTURE_MANIFEST) != record.get("source_manifest_sha256")
            or any(source_inputs.get(relative) != digest for relative, digest in files.items())):
        raise ValueError("frozen fixture evidence differs from the native build source contract")
    if manifest.get("files") != sorted(files):
        raise ValueError("frozen fixture roster differs from its source contract")

def workspace_gitlink(path: Path) -> dict:
    record = json.loads(path.read_text())
    if not isinstance(record, dict):
        raise ValueError("workspace Gitlink input must be an object")
    expected = {"schema": 1, "path": ".exomonad/workspace", "mode": "160000", "revision": record.get("revision")}
    if record != expected or not isinstance(record["revision"], str) or re.fullmatch(r"[0-9a-f]{40}", record["revision"]) is None:
        raise ValueError("workspace Gitlink input must describe one exact recorded submodule revision")
    return record

def verify_workspace_gitlink(source: Path, path: Path) -> dict:
    record = workspace_gitlink(path)
    actual = subprocess.check_output([
        "git", "-C", str(source), "ls-tree", "HEAD", "--", record["path"],
    ], text=True)
    expected = f'{record["mode"]} commit {record["revision"]}\t{record["path"]}\n'
    if actual != expected:
        raise ValueError("bundled workspace Gitlink differs from the source HEAD recorded submodule")
    return record

def verify_workspace_bundle(bundle: Path, record: dict, git: Path) -> None:
    heads = subprocess.check_output([str(git), "bundle", "list-heads", str(bundle)], text=True)
    if heads != f'{record["revision"]} HEAD\n{record["revision"]} refs/heads/workspace\n':
        raise ValueError("workspace Git bundle differs from its exact recorded Gitlink")
    # Import into an empty repository to reject prerequisite-only or damaged
    # bundles. Git verifies the original commit and all reachable object hashes.
    with tempfile.TemporaryDirectory(prefix="qualify-workspace-git-") as temporary:
        repository = Path(temporary) / "workspace.git"
        subprocess.run([str(git), "-c", "protocol.file.allow=always", "clone", "--quiet",
                        "--bare", "--", str(bundle), str(repository)], check=True)
        actual = subprocess.check_output([str(git), "-C", str(repository), "rev-parse",
                                          "refs/heads/workspace^{commit}"], text=True).strip()
        if actual != record["revision"]:
            raise ValueError("workspace bundle contains a different commit object")
        subprocess.run([str(git), "-C", str(repository), "fsck", "--no-dangling"], check=True,
                       stdout=subprocess.DEVNULL)

_VERIFIED_CATALOG_ISSUER = object()


def _canonical_json(value: dict) -> bytes:
    return json.dumps(value, sort_keys=True, separators=(",", ":")).encode()


class _VerifiedNativeCatalog:
    __slots__ = ("bundle_root", "catalog_contract", "root_entry_contract", "builtin_entries_contract",
                 "source_selection", "snapshot_root", "_issuer")

    def __init__(self, bundle_root: Path, catalog_contract: bytes, root_entry_contract: bytes, builtin_entries_contract: bytes,
                 source_selection: bytes, snapshot_root: str, issuer: object):
        object.__setattr__(self, "bundle_root", bundle_root)
        object.__setattr__(self, "catalog_contract", catalog_contract)
        object.__setattr__(self, "root_entry_contract", root_entry_contract)
        object.__setattr__(self, "builtin_entries_contract", builtin_entries_contract)
        object.__setattr__(self, "source_selection", source_selection)
        object.__setattr__(self, "snapshot_root", snapshot_root)
        object.__setattr__(self, "_issuer", issuer)

    def __setattr__(self, name, value):
        raise AttributeError("verified native catalog capsules are immutable")


def _verify_native_catalog_bundle(root: Path, tools: Path, contract: dict, *,
                                  _registered_roots: _RegisteredGcRoots | None = None) -> _VerifiedNativeCatalog:
    root = root.resolve(strict=True)
    catalog = verify_native_catalog(root, tools, _registered_roots=_registered_roots)
    root_entry = verify_native_root_entry(root, contract["native_catalog"])
    builtin_entries = verify_native_builtin_entries(root, contract["native_catalog"])
    if catalog != contract["native_catalog"]:
        raise ValueError("native catalog validation differs from the owning build contract")
    if root_entry != contract["native_root_entry"]:
        raise ValueError("prepared root entry validation differs from the owning build contract")
    selection = catalog["source_selection"]
    return _VerifiedNativeCatalog(
        root, _canonical_json(contract["native_catalog"]),
        _canonical_json(contract["native_root_entry"]),
        _canonical_json(builtin_entries),
        _canonical_json(selection), selection["snapshot_root"],
        _VERIFIED_CATALOG_ISSUER)


class CompilerPackageScope(Enum):
    OBSERVATION_ONLY = "observation-only"
    ROOTED_SERVICE = "rooted-service"


def _native_environment(root: Path, verified_catalog: _VerifiedNativeCatalog | None = None,
                        tools: Path | None = None, *, package_scope: CompilerPackageScope) -> dict:
    root = root.resolve(strict=True)
    if tools is None:
        tools = native_runtime_tools(root / "share/exomonad/runtime-tools")
    ghc = (root / "share/exomonad/ghc-libdir.txt").read_text().strip()
    environment = {
        "TIDEPOOL_EXTRACT": str(root / "bin/tidepool-extract"),
        "TIDEPOOL_EXTRACT_WORKER": str(root / "bin/tidepool-extract-bin"),
        "TIDEPOOL_COMPILER_DEPLOYMENT": str(root / "share/exomonad/compiler-deployment.json"),
        "TIDEPOOL_PRELUDE_DIR": str(root / "share/exomonad/stdlib"),
        "TIDEPOOL_GHC_LIBDIR": ghc,
        "EXOMONAD_EMBEDDED_ASSET_ROOT": str(root / "share/exomonad/web"),
        "EXOMONAD_WORKSPACE_GITLINK": str(root / "share/exomonad/workspace-gitlink.json"),
        "EXOMONAD_WORKSPACE_GIT_BUNDLE": str(root / "share/exomonad/workspace.bundle"),
        "TIDEPOOL_TEST_FIXTURE_ROOT": str(root / TEST_FIXTURE_ROOT),
        "TIDEPOOL_RECIPE_WORKSPACE": str(root / RECIPE_WORKSPACE_ROOT / ".exomonad"),
        "EXOMONAD_NIX_BIN": str(root / "share/exomonad/runtime-tools/bin/nix"),
        "LD_LIBRARY_PATH": str(root / "lib/tidepool"),
        "PATH": str(tools / "bin") + ":" + str(root / "bin"),
        "TIDEPOOL_KEEP_TEST_LOGS": "1",
    }
    service_config = root / "share/exomonad/compiler-service/compiler-service-source.bin"
    if package_scope is CompilerPackageScope.ROOTED_SERVICE:
        environment.pop("LD_LIBRARY_PATH")
        configuration_hash = sha256(service_config)
        if (service_config.parent / "compiler-service-source.sha256").read_text() != configuration_hash + "\n":
            raise ValueError("frozen compiler service configuration seal changed")
        environment["TIDEPOOL_COMPILER_SERVICE_SOURCE_CONFIG"] = str(service_config)
        environment["TIDEPOOL_COMPILER_SERVICE_SOURCE_CONFIG_SHA256"] = configuration_hash
    elif package_scope is not CompilerPackageScope.OBSERVATION_ONLY:
        raise ValueError("unsupported compiler package scope")

    contract = json.loads((root / "share/exomonad/native-build-contract.json").read_text())
    environment.update(offline_compilers(contract.get("offline_compilers")))
    if contract["stdlib_mode"] == "catalog-backed":
        if (not isinstance(verified_catalog, _VerifiedNativeCatalog)
                or verified_catalog._issuer is not _VERIFIED_CATALOG_ISSUER
                or verified_catalog.bundle_root != root
                or verified_catalog.catalog_contract != _canonical_json(contract["native_catalog"])
                or verified_catalog.root_entry_contract != _canonical_json(contract["native_root_entry"])
                or verified_catalog.builtin_entries_contract != _canonical_json(contract["native_builtin_entries"])):
            raise ValueError("catalog-backed environment requires this bundle's verified catalog and root entry")
        selection = json.loads(verified_catalog.source_selection)
        if selection.get("snapshot_root") != verified_catalog.snapshot_root:
            raise ValueError("verified native catalog selection was altered")
        environment["TIDEPOOL_COMPILER_MODULES"] = str(root / "share/exomonad/catalog/catalog.json")
        environment["TIDEPOOL_PREPARED_ROOT_ENTRY"] = str(root / "share/exomonad/root-entry")
        environment["TIDEPOOL_PREPARED_BUILTIN_ENTRIES"] = str(root / "share/exomonad/builtin-entries")
        environment["TIDEPOOL_PRELUDE_DIR"] = str(Path(selection["snapshot_root"]) / "lib")
    elif contract["stdlib_mode"] != "source-backed":
        raise ValueError("unsupported native stdlib mode")
    elif verified_catalog is not None:
        raise ValueError("source-backed environment cannot consume a catalog validation")
    return environment


def native_environment(root: Path, *, package_scope: CompilerPackageScope) -> dict:
    root = root.resolve(strict=True)
    tools = native_runtime_tools(root / "share/exomonad/runtime-tools")
    contract = json.loads((root / "share/exomonad/native-build-contract.json").read_text())
    verified_catalog = None
    if contract["stdlib_mode"] == "catalog-backed":
        verified_catalog = _verify_native_catalog_bundle(root, tools, contract)
    return _native_environment(root, verified_catalog, tools, package_scope=package_scope)

def execution_environment(descriptor: dict) -> dict:
    environment = dict(os.environ)
    # No resident endpoint, project catalog or compiler selection may override
    # the pair and source mode that the exact bundle was qualified with.
    for key in UNSET_ENVIRONMENT:
        environment.pop(key, None)
    environment.update(descriptor["environment"])
    return environment


def qualification_execution_environment(descriptor: dict, *, inherit_parent: bool = True) -> dict:
    """Qualification may resolve only already retained Nix inputs."""
    environment = execution_environment(descriptor) if inherit_parent else dict(descriptor["environment"])
    environment["EXOMONAD_NIX_OFFLINE"] = "1"
    return environment


class NativeRunnerResources(NamedTuple):
    """Path declarations from a bundle environment, not ambient selections.

    The qualification owner has already verified these inputs. The runner still
    resolves each declared path and clears undeclared compiler selectors before
    execution; this selection grants no artifact or compiler authority.
    """
    names: tuple[str, ...]

    @classmethod
    def from_environment(cls, environment: dict, *, require_catalog: bool = False):
        return cls(tuple(name for name in (
            *OFFLINE_COMPILERS,
            "TIDEPOOL_EXTRACT", "TIDEPOOL_EXTRACT_WORKER", "TIDEPOOL_COMPILER_DEPLOYMENT",
            "TIDEPOOL_COMPILER_SERVICE_SOURCE_CONFIG",
            "TIDEPOOL_COMPILER_MODULES", "TIDEPOOL_PREPARED_ROOT_ENTRY",
            "TIDEPOOL_PREPARED_BUILTIN_ENTRIES", "TIDEPOOL_TEST_FIXTURE_ROOT", "TIDEPOOL_RECIPE_WORKSPACE",
        ) if name in environment or (require_catalog and name == "TIDEPOOL_COMPILER_MODULES")))

    def arguments(self) -> list[str]:
        return [argument for name in self.names for argument in ("--resource-env", name)]

def elf_interpreter(path: Path) -> str | None:
    with path.open("rb") as source:
        header = source.read(64)
        if header[:4] != b"\x7fELF" or header[4:6] != b"\x02\x01":
            raise ValueError(f"expected native ELF64 little-endian executable: {path}")
        offset, entry_size, count = struct.unpack_from("<Q", header, 32)[0], *struct.unpack_from("<HH", header, 54)
        for index in range(count):
            source.seek(offset + index * entry_size)
            entry = source.read(entry_size)
            if struct.unpack_from("<I", entry)[0] == 3:  # PT_INTERP
                position, length = struct.unpack_from("<Q", entry, 8)[0], struct.unpack_from("<Q", entry, 32)[0]
                if length > 4096:
                    raise ValueError("ELF interpreter exceeds path bound")
                source.seek(position)
                return source.read(length).rstrip(b"\0").decode()
    return None

def loader_evidence(root: Path, environment: dict) -> dict:
    """Inspect the actual ELF loader resolution, not assumed worker link style."""
    evidence = {}
    for name in ("exomonad-unwrapped", "exomonad-view-helper", "tidepool-extract", "tidepool-extract-bin", "tidepool-tests"):
        path = root / "bin" / name
        interpreter = elf_interpreter(path)
        if interpreter is None:
            evidence[name] = {"linkage": "static"}
            continue
        loader = nix_path(Path(interpreter))
        result = _package_subprocess([str(loader), "--list", str(path)], env=environment,
                                     text=True, capture_output=True, check=True, timeout=30)
        libraries = {}
        for match in re.finditer(r"(?:=>\s+)?(/[\S]+)\s+\(0x", result.stdout):
            selected = Path(match[1]).resolve(strict=True)
            if not (selected.is_relative_to(root) or str(selected).startswith("/nix/store/")):
                raise ValueError(f"{name} still loads a non-deployment library: {selected}")
            libraries[str(selected)] = (
                {"sha256": sha256(selected)} if selected.is_relative_to(root)
                else {"store_path": str(store_root(selected))})
        if "not found" in result.stdout:
            raise ValueError(f"unresolved native runtime dependency: {name}")
        evidence[name] = {"linkage": "dynamic", "loader": str(loader), "loader_store_path": str(store_root(loader)),
                          "libraries": libraries,
                          "stdout": re.sub(r"0x[0-9a-f]+", "<address>", result.stdout)}
    return evidence

def assemble(args) -> None:
    tools, ghc = native_runtime_tools(args.runtime_tools), nix_path(args.ghc_libdir)
    compilers = offline_compilers(dict(zip(OFFLINE_COMPILERS, (str(args.rustc), str(args.cc)))))
    root = args.output.resolve()
    root.mkdir(parents=True, exist_ok=True)
    (root / "bin").mkdir(exist_ok=True)
    (root / "lib/tidepool").mkdir(parents=True, exist_ok=True)
    shared = root / "share/exomonad"
    shared.mkdir(parents=True, exist_ok=True)
    for name, source in (("exomonad-unwrapped", args.host), ("exomonad-view-helper", args.view_helper),
                         ("tidepool-extract", args.frontend), ("tidepool-extract-bin", args.worker),
                         ("tidepool-tests", args.libtest)):
        shutil.copy2(source.resolve(strict=True), root / "bin" / name)
    sources = [("web", args.assets / "web"), ("browser-driver", args.browser_driver)]
    if getattr(args, "catalog", None) is None:
        sources.extend([("stdlib", args.sources / "lib"), ("actors", args.sources / "actors")])
    for name, source in sources:
        shutil.copytree(source, shared / name, symlinks=False)
    for source in args.libraries.iterdir():
        shutil.copy2(source.resolve(strict=True), root / "lib/tidepool" / source.name)
    copy_harness_performance_roster(args.build_sources, root)
    source_inputs = {path.relative_to(args.build_sources).as_posix(): sha256(path)
                     for path in sorted(args.build_sources.rglob("*")) if path.is_file()}
    fixture_record = copy_test_fixtures(args.build_sources, args.fixture_manifest,
                                        args.test_fixtures, shared)
    recipe_record = copy_recipe_workspace(source_inputs, args.recipe_workspace, root)
    shutil.copy2(args.harness_revision, shared / "harness-source-revision.txt")
    shutil.copy2(args.workspace_gitlink, shared / "workspace-gitlink.json")
    shutil.copy2(args.workspace_git_bundle, shared / "workspace.bundle")
    verify_workspace_bundle(shared / "workspace.bundle", workspace_gitlink(shared / "workspace-gitlink.json"), tools / "bin/git")
    (shared / "runtime-tools").symlink_to(tools)
    (shared / "ghc-libdir.txt").write_text(str(ghc) + "\n")
    wrapper = root / "bin/exomonad"
    wrapper.write_text(f"#!{tools}/bin/bash\n" + args.entrypoint_template.read_text().split("\n", 1)[1])
    wrapper.chmod(0o755)
    contract = {
        "profile": args.profile, "feature_profile": "embedded-native", "stdlib_mode": "source-backed", "startup_mode": "unprepared",
        "source_inputs": source_inputs, "source_inputs_sha256": digest_inventory(source_inputs),
        "offline_compilers": compilers,
        "browser_driver": browser_driver_record(shared / "browser-driver", source_inputs),
        "test_fixtures": fixture_record,
        "recipe_workspace": recipe_record,
        "artifacts": {relative: {"target": target, "sha256": sha256(root / relative)}
                      for relative, target in ARTIFACT_TARGETS.items()},
    }
    if getattr(args, "catalog", None) is not None:
        if getattr(args, "root_entry", None) is None:
            raise ValueError("qualified catalog-backed assembly requires a complete prepared root entry")
        shutil.copytree(args.catalog, shared / "catalog", symlinks=False)
        shutil.copytree(args.root_entry, shared / "root-entry", symlinks=False)
        for name in BUILTIN_ENTRY_SOURCES:
            source = getattr(args, name + "_entry", None)
            if source is None:
                raise ValueError("prepared assembly requires both built-in installer entries")
            shutil.copytree(source, shared / "builtin-entries" / name, symlinks=False)
        receipt = json.loads((shared / "catalog" / NATIVE_CATALOG_BUILD).read_text())
        contract["stdlib_mode"] = "catalog-backed"
        contract["startup_mode"] = "prepared"
        contract["native_catalog"] = {key: receipt[key] for key in
            ("catalog_sha256", "source_selection", "source_inventory_sha256", "product_inventory_sha256")}
        entry_receipt = json.loads((shared / "root-entry" / NATIVE_ROOT_ENTRY_BUILD).read_text())
        contract["native_root_entry"] = {key: entry_receipt[key] for key in
            ("manifest_sha256", "source_selection", "source_inventory_sha256", "product_inventory_sha256")}
        contract["generated_root_source"] = catalog_source_metadata(
            Path(receipt["source_selection"]["snapshot_root"]))["root_entry"]
        contract["generated_builtin_sources"] = catalog_source_metadata(
            Path(receipt["source_selection"]["snapshot_root"]))["builtin_entries"]
        contract["native_builtin_entries"] = {}
        for name in BUILTIN_ENTRY_SOURCES:
            builtin_receipt = json.loads((shared / "builtin-entries" / name / NATIVE_ROOT_ENTRY_BUILD).read_text())
            contract["native_builtin_entries"][name] = {key: builtin_receipt[key] for key in
                ("manifest_sha256", "source_selection", "source_inventory_sha256", "product_inventory_sha256")}
    verify_harness_performance_roster(root, contract)
    write_json(shared / "native-build-contract.json", contract)
    if contract["stdlib_mode"] == "catalog-backed":
        verify_native_catalog(root, tools)
        verify_native_root_entry(root, contract["native_catalog"])
        verify_native_builtin_entries(root, contract["native_catalog"])

def freeze(args) -> Path:
    browser_node = browser_node_executable(args.browser_node)
    tools = native_runtime_tools(args.bundle / "share/exomonad/runtime-tools")
    source = args.source_root.resolve(strict=True)
    oid = subprocess.check_output(["git", "-C", str(source), "rev-parse", "HEAD"], text=True).strip()
    if subprocess.check_output(["git", "-C", str(source), "status", "--porcelain", "--untracked-files=no", "--ignore-submodules=untracked"], text=True).strip():
        raise ValueError("commit tracked source changes before freezing qualification")
    submodules = []
    for row in subprocess.check_output(["git", "-C", str(source), "submodule", "status", "--recursive"], text=True).splitlines():
        if row[:1] != " ":
            raise ValueError(f"recorded source submodule must be initialized at its pinned commit: {row}")
        revision, relative = row[1:].split()[:2]
        selected = source / relative
        if subprocess.check_output(["git", "-C", str(selected), "status", "--porcelain", "--untracked-files=no", "--ignore-submodules=untracked"], text=True).strip():
            raise ValueError(f"recorded source submodule has tracked changes: {relative}")
        submodules.append({"path": relative, "source_oid": revision})
    contract = json.loads((args.bundle / "share/exomonad/native-build-contract.json").read_text())
    if contract["feature_profile"] != "embedded-native" or contract["stdlib_mode"] not in ("source-backed", "catalog-backed"):
        raise ValueError("qualification requires a supported native bundle")
    verify_build_contract(source, args.bundle, contract, args.expect_profile)
    fixture_source_manifest, fixture_source_hashes = fixture_manifest(source)
    required_fixture_inputs = {TEST_FIXTURE_MANIFEST: sha256(source / TEST_FIXTURE_MANIFEST), **fixture_source_hashes}
    if any(contract["source_inputs"].get(name) != digest
           for name, digest in required_fixture_inputs.items()):
        raise ValueError("native build contract does not retain the exact fixture manifest and source bytes")
    recorded_workspace = verify_workspace_gitlink(source, args.bundle / "share/exomonad/workspace-gitlink.json")
    verify_workspace_bundle(args.bundle / "share/exomonad/workspace.bundle", recorded_workspace,
                            tools / "bin/git")
    original_sources = None
    if contract["stdlib_mode"] == "catalog-backed":
        selection = verify_native_catalog(args.bundle, tools)["source_selection"]
        verify_native_root_entry(args.bundle, contract["native_catalog"])
        original_sources = Path(selection["snapshot_root"])
    haskell_sources = declared_haskell_sources(source, args.bundle, original_sources,
                                             contract.get("generated_root_source"))
    lock = tomllib.loads((source / "Cargo.lock").read_text())
    harness = [row for row in lock["package"] if row["name"] == "harness"]
    if len(harness) != 1:
        raise ValueError("expected one exact Harness dependency")
    matched = re.fullmatch(r"git\+https://github\.com/tidepool-heavy-industries/exomonad-harness\.git\?rev=([0-9a-f]{40})#\1", harness[0]["source"])
    if matched is None:
        raise ValueError("Harness Cargo pin must match its exact resolved revision")
    revision = matched[1]
    if (args.bundle / "share/exomonad/harness-source-revision.txt").read_text().strip() != revision:
        raise ValueError("bundle web/host Harness provenance differs from the source pin")
    commands = json.loads(args.build_commands.read_text())
    if not isinstance(commands, list) or not commands or any(not isinstance(command, list) or not command or not all(isinstance(word, str) for word in command) for command in commands):
        raise ValueError("--build-commands must be a JSON array of actual argv arrays")
    root = args.output.absolute()
    if root != root.resolve():
        raise ValueError("freeze requires a canonical final bundle path")
    root.mkdir(parents=True, exist_ok=False)
    # Dereference Buck source trees; retain only the declared Nix tool closure.
    shutil.copytree(args.bundle, root, symlinks=False, dirs_exist_ok=True,
                    ignore=lambda directory, names: ["runtime-tools"] if Path(directory).name == "exomonad" else [])
    (root / "share/exomonad/runtime-tools").symlink_to((args.bundle / "share/exomonad/runtime-tools").resolve(strict=True))
    shutil.copy2(source / "build/rust/isolated-libtest.py", root / "share/exomonad/isolated-libtest.py")
    shutil.copy2(source / "build/package/qualification.py", root / "share/exomonad/qualification.py")
    shutil.copy2(source / "build/package/owned_service_report.py", root / "share/exomonad/owned_service_report.py")
    shutil.copy2(source / "scripts/harness-usecase-perf-report.py",
                 root / "share/exomonad/harness-usecase-perf-report.py")
    shutil.copy2(source / "build/package/packaged-catalog-consumer.sh", root / "share/exomonad/packaged-catalog-consumer.sh")
    fixture_record = freeze_test_fixtures(source, args.bundle)
    if fixture_record["manifest"] != fixture_source_manifest or fixture_record["files"] != fixture_source_hashes:
        raise ValueError("assembled fixture resources differ from recorded source")
    verify_fixture_source_contract(fixture_record, contract)
    environment = native_environment(root, package_scope=CompilerPackageScope.OBSERVATION_ONLY)
    environment.update(TIDEPOOL_BROWSER_NODE=str(browser_node),
                       TIDEPOOL_BROWSER_DRIVER=str(root / "share/exomonad/browser-driver/driver.mjs"),
                       PLAYWRIGHT_BROWSERS_PATH=str(nix_path(args.playwright_browsers)))
    compiler = root / "share/exomonad/compiler-deployment.json"
    subprocess.run([environment["TIDEPOOL_EXTRACT"], "--compiler-deployment-manifest", str(compiler)],
                   env=execution_environment({"environment": environment}), check=True, timeout=60)
    authority = json.loads(compiler.read_text())
    for key, selected in (("frontend_path", environment["TIDEPOOL_EXTRACT"]), ("worker_path", environment["TIDEPOOL_EXTRACT_WORKER"]), ("ghc_libdir", environment["TIDEPOOL_GHC_LIBDIR"])):
        if authority[key] != selected:
            raise ValueError(f"compiler manifest does not bind its final deployment path: {key}")
    declare_compiler_service_source(argparse.Namespace(
        frontend=Path(environment["TIDEPOOL_EXTRACT"]), worker=Path(environment["TIDEPOOL_EXTRACT_WORKER"]),
        ghc_libdir=Path(environment["TIDEPOOL_GHC_LIBDIR"]), runtime_tools=tools,
        output=root / "share/exomonad/compiler-service", profile=args.expect_profile,
        frozen_descriptor=root / DESCRIPTOR, source_oid=oid,
        build_contract_sha256=sha256(root / "share/exomonad/native-build-contract.json")))
    shutil.copyfile(root / "share/exomonad/compiler-service/compiler-deployment.json", compiler)
    service_record_path = root / "share/exomonad/compiler-service/compiler-service-source.json"
    service_record = json.loads(service_record_path.read_text())
    environment.pop("LD_LIBRARY_PATH")
    environment["TIDEPOOL_COMPILER_SERVICE_SOURCE_CONFIG"] = str(
        root / "share/exomonad/compiler-service/compiler-service-source.bin")
    environment["TIDEPOOL_COMPILER_SERVICE_SOURCE_CONFIG_SHA256"] = sha256(
        root / "share/exomonad/compiler-service/compiler-service-source.bin")
    external = {}
    for key in ("TIDEPOOL_GHC_LIBDIR", "TIDEPOOL_BROWSER_NODE", "PLAYWRIGHT_BROWSERS_PATH", *OFFLINE_COMPILERS):
        path = nix_path(Path(environment[key]))
        external[key] = {"path": str(path), "store_path": str(store_root(path))}
    tools = (root / "share/exomonad/runtime-tools").resolve(strict=True)
    external["runtime_tools"] = {"path": str(tools), "store_path": str(store_root(tools))}
    evidence = loader_evidence(root, execution_environment({"environment": environment}))
    selected = [Path(item["path"]) for item in external.values()]
    selected += [Path(path) for path in service_record["nix_closure"]["roots"]]
    for item in evidence.values():
        if item["linkage"] == "dynamic":
            selected.append(Path(item["loader"]))
            selected.extend(Path(path) for path in item["libraries"] if path.startswith("/nix/store/"))
    if contract["stdlib_mode"] == "catalog-backed":
        selected.append(Path(contract["native_catalog"]["source_selection"]["snapshot_root"]))
    closure, gc_roots = pin_nix_closure(root, tools, selected)
    if contract["stdlib_mode"] == "catalog-backed":
        transfer_catalog_retention(root, contract, gc_roots, tools)
    copied_log = root / "share/exomonad/build.log"
    shutil.copy2(args.build_log, copied_log)
    descriptor = {
        "schema": QUALIFICATION_SCHEMA, "kind": "native-runtime-qualification", "bundle_root": str(root),
        "source_oid": oid, "harness_revision": revision, **contract,
        "source_submodules": submodules,
        "workspace_gitlink": recorded_workspace,
        "test_fixtures": fixture_record,
        "declared_haskell_sources": haskell_sources,
        "source_metadata_inputs": {name: sha256(source / name) for name in ("Cargo.toml", "Cargo.lock", "flake.nix", "flake.lock", "scripts/native-profile.toml")},
        "build": {"commands": commands, "log": str(copied_log), "log_sha256": sha256(copied_log)},
        "environment": environment, "external_inputs": external, "elf_runtime": evidence,
        "nix_closure": closure, "gc_roots": gc_roots,
        "programs": programs(root), "cohorts": cohorts(),
        "compiler_service_source": {
            "record_path": str(service_record_path), "record_sha256": sha256(service_record_path),
            "source_id": service_record["source_id"], "profile_id": service_record["profile_id"],
            "launch_configuration_sha256": environment["TIDEPOOL_COMPILER_SERVICE_SOURCE_CONFIG_SHA256"]},
    }
    descriptor["inventory"] = inventory(root, [DESCRIPTOR])
    descriptor["inventory_sha256"] = digest_inventory(descriptor["inventory"])
    destination = root / DESCRIPTOR
    write_json(destination, descriptor)
    verify(destination)
    for path in root.rglob("*"):
        if not path.is_symlink():
            path.chmod(path.stat().st_mode & ~0o222)
    root.chmod(root.stat().st_mode & ~0o222)
    return destination

def verify_frozen_inventory(root: Path, descriptor: dict) -> dict:
    observed = inventory(root, [DESCRIPTOR])
    if observed != descriptor["inventory"]:
        raise ValueError("frozen runtime inventory changed")
    if digest_inventory(descriptor["inventory"]) != descriptor["inventory_sha256"]:
        raise ValueError("runtime inventory digest mismatch")
    return observed

def verify(path: Path) -> dict:
    descriptor = json.loads(path.read_text())
    root = Path(descriptor["bundle_root"])
    if not root.is_absolute() or root != root.resolve(strict=True) or path.absolute() != root / DESCRIPTOR or descriptor["schema"] != QUALIFICATION_SCHEMA or descriptor["kind"] != "native-runtime-qualification":
        raise ValueError("qualification descriptor was relocated or has an unsupported schema")
    if descriptor["stdlib_mode"] not in ("source-backed", "catalog-backed") or descriptor["feature_profile"] != "embedded-native":
        raise ValueError("qualification is not the selected native source mode")
    if descriptor["programs"] != programs(root) or descriptor["cohorts"] != cohorts():
        raise ValueError("qualification cannot replace its owned programs or mandatory test cohorts")
    observed_inventory = verify_frozen_inventory(root, descriptor)
    verify_frozen_test_fixtures(root, descriptor["test_fixtures"])
    contract = json.loads((root / "share/exomonad/native-build-contract.json").read_text())
    verify_fixture_source_contract(descriptor["test_fixtures"], contract)
    if any(descriptor.get(field) != contract.get(field) for field in (*BUILD_CONTRACT_FIELDS, "native_catalog", "native_root_entry", "native_builtin_entries", "generated_root_source", "generated_builtin_sources")):
        raise ValueError("qualification differs from the owning native build contract")
    if not contract["source_inputs"] or digest_inventory(contract["source_inputs"]) != contract["source_inputs_sha256"]:
        raise ValueError("native build source manifest is missing or has an invalid digest")
    verify_artifact_contract(root, contract, observed_inventory)
    if workspace_gitlink(root / "share/exomonad/workspace-gitlink.json") != descriptor["workspace_gitlink"]:
        raise ValueError("qualification differs from its recorded workspace Gitlink")
    if descriptor["environment"].get("TIDEPOOL_TEST_FIXTURE_ROOT") != str(root / TEST_FIXTURE_ROOT):
        raise ValueError("qualification does not bind the frozen test fixture tree")
    if set(descriptor["external_inputs"]) != EXTERNAL_INPUTS:
        raise ValueError("qualification requires every declared Nix runtime input")
    for item in descriptor["external_inputs"].values():
        selected = nix_path(Path(item["path"]))
        if str(store_root(selected)) != item["store_path"]:
            raise ValueError(f"declared Nix selection changed: {selected}")
    browser_node = browser_node_executable(
        Path(descriptor["external_inputs"]["TIDEPOOL_BROWSER_NODE"]["path"]))
    selected_compilers = offline_compilers(contract.get("offline_compilers"))
    if any(descriptor["external_inputs"][name]["path"] != selected_compilers[name]
           for name in OFFLINE_COMPILERS):
        raise ValueError("retained offline compiler differs from the assembled compiler contract")
    tools = native_runtime_tools(Path(descriptor["external_inputs"]["runtime_tools"]["path"]))
    registered_roots = _RegisteredGcRoots(tools, descriptor["nix_closure"]["roots"])
    expected_roots = {item["store_path"] for item in descriptor["external_inputs"].values()}
    if not isinstance(descriptor.get("compiler_service_source"), dict):
        raise ValueError("current frozen qualification requires its compiler service source")
    service = descriptor["compiler_service_source"]
    record_path = root / "share/exomonad/compiler-service/compiler-service-source.json"
    if service.get("record_path") != str(record_path) or sha256(record_path) != service.get("record_sha256"):
        raise ValueError("frozen compiler package source record changed")
    record = json.loads(record_path.read_text())
    if (record.get("source_id") != service.get("source_id") or _package_source_id(record) != service.get("source_id")
            or record.get("profile_id") != service.get("profile_id")
            or record.get("declaration") != {
                "kind": "frozen-native-bundle", "descriptor": str(path), "source_oid": descriptor["source_oid"],
                "build_contract_sha256": sha256(root / "share/exomonad/native-build-contract.json")}
            or service.get("launch_configuration_sha256") != sha256(root / "share/exomonad/compiler-service/compiler-service-source.bin")):
        raise ValueError("frozen compiler package source association changed")
    expected_roots.update(record["nix_closure"]["roots"])
    verified_catalog = None
    if descriptor["stdlib_mode"] == "catalog-backed":
        verified_catalog = _verify_native_catalog_bundle(
            root, tools, contract, _registered_roots=registered_roots)
        expected_roots.add(verified_catalog.snapshot_root)
    for item in descriptor["elf_runtime"].values():
        if item["linkage"] == "dynamic":
            expected_roots.add(item["loader_store_path"])
            expected_roots.update(library["store_path"] for library in item["libraries"].values() if "store_path" in library)
    if descriptor["nix_closure"]["roots"] != sorted(expected_roots):
        raise ValueError("Nix closure does not retain every selected runtime dependency")
    if nix_metadata(tools, descriptor["nix_closure"]["roots"]) != descriptor["nix_closure"]:
        raise ValueError("declared immutable Nix closure identity changed")
    expected_gc_roots = {str(root / "share/exomonad/gc-roots" / hashlib.sha256(selected.encode()).hexdigest()): selected
                         for selected in expected_roots}
    if len(descriptor["gc_roots"]) != len(expected_gc_roots) or {item["path"]: item["store_path"] for item in descriptor["gc_roots"]} != expected_gc_roots:
        raise ValueError("deployment must pin exactly its declared Nix runtime roots")
    for pinned in descriptor["gc_roots"]:
        if not _package_root_present(pinned):
            raise ValueError("deployment Nix GC root was removed or changed")
    verify_registered_gc_roots(tools, descriptor["gc_roots"], registered_roots)
    expected_environment = _native_environment(root, verified_catalog, tools, package_scope=CompilerPackageScope.ROOTED_SERVICE)
    expected_environment.update(
        TIDEPOOL_BROWSER_NODE=str(browser_node),
        TIDEPOOL_BROWSER_DRIVER=str(root / "share/exomonad/browser-driver/driver.mjs"),
        PLAYWRIGHT_BROWSERS_PATH=descriptor["external_inputs"]["PLAYWRIGHT_BROWSERS_PATH"]["path"],
    )
    if descriptor["environment"] != expected_environment:
        raise ValueError("qualification cannot replace its declared runtime environment")
    if loader_evidence(root, execution_environment(descriptor)) != descriptor["elf_runtime"]:
        raise ValueError("native runtime loader dependency resolution changed")
    return descriptor

def compiler_trace_selection(execution: dict, profile: str) -> bool:
    """An applied compiler writer, not a requested label, owns capture evidence."""
    expected_path = str(Path(execution.get("artifact_root", "/missing")) / "compiler")
    roots = (execution.get("diagnostic_summaries") or {}).get("owned_compiler_roots", [])
    selected = [root for root in roots if root.get("path") == expected_path]
    if len(selected) != 1:
        return False
    capture = selected[0].get("trace_capture") or {}
    receipts = capture.get("applied_profiles", [])
    if capture.get("complete") is not True or len(receipts) != 1:
        return False
    receipt = receipts[0]
    boots = capture.get("compiler_boots", [])
    if (len(boots) != 1 or type(receipt.get("process_id")) is not int
            or receipt["process_id"] <= 0 or type(boots[0].get("daemon_pid")) is not int
            or receipt["process_id"] != boots[0]["daemon_pid"]):
        return False
    if (receipt.get("profile") != profile
            or receipt.get("raw_detail") != ("debug" if profile == "full" else "off")
            or type(receipt.get("filter_contract")) is not int or receipt["filter_contract"] != 1
            or receipt.get("writer") != str(Path(expected_path) / "compiler.jsonl")):
        return False
    if profile == "minimal" and (type(capture.get("raw_detail_lines")) is not int or capture["raw_detail_lines"] != 0):
        return False
    physical = selected[0].get("physical_compiler_timing") or {}
    return (physical.get("request_count_complete") is True
            and physical.get("request_identities_truncated") is False
            and type(physical.get("unclassified_request_records")) is int
            and physical["unclassified_request_records"] == 0
            and type(physical.get("physical_request_count")) is int
            and physical["physical_request_count"] >= 0
            and (physical["physical_request_count"] == 0
                 or type(capture.get("summary_lines")) is int and capture["summary_lines"] > 0))


def run_cohort(args) -> int:
    """Keep owner signal handling active through report publication."""
    with qualification_signal_owner():
        return _run_cohort(args)


def _run_cohort(args) -> int:
    if 'TIDEPOOL_HOSTED_STARTUP_DIAGNOSTIC_SECONDS' in os.environ:
        raise ValueError('diagnostic startup overrides cannot qualify a frozen cohort')
    compiler_workers = getattr(args, 'compiler_workers', None)
    if compiler_workers is not None and (type(compiler_workers) is not int or compiler_workers <= 0):
        raise ValueError('--compiler-workers must be positive')
    allowances = {name: getattr(args, name, None) for name in ('foreground_jobs', 'preparation_jobs')}
    for name, value in allowances.items():
        if value is not None and (type(value) is not int or not 0 < value < 1 << 32):
            raise ValueError('--' + name.replace('_', '-') + ' must be a positive u32')
    if args.jobs <= 0:
        raise ValueError("--jobs must be positive")
    if args.service_slice is not None and not args.delegated_service:
        raise ValueError("--service-slice requires --delegated-service")
    service_slice = (args.service_slice or "app.slice") if args.delegated_service else None
    if service_slice is not None and not re.fullmatch(r"[A-Za-z0-9_.@:-]+\.slice", service_slice):
        raise ValueError("--service-slice must name one systemd slice")
    descriptor = verify(args.descriptor.absolute())
    tools = Path(descriptor["external_inputs"]["runtime_tools"]["path"])
    cohort = descriptor["cohorts"][args.cohort]
    requested_tests = getattr(args, "exact_test", None)
    if requested_tests is not None:
        if not requested_tests or any(not name for name in requested_tests):
            raise ValueError("--exact-test requires a nonempty cohort selection")
        if len(set(requested_tests)) != len(requested_tests):
            raise ValueError("--exact-test cannot repeat a test")
        if not set(requested_tests) <= set(cohort["tests"]):
            raise ValueError("--exact-test must select only tests in the sealed cohort")
    selected_tests = [name for name in cohort["tests"]
                      if requested_tests is None or name in requested_tests]
    selected_count = len(selected_tests)
    selected_timeouts = {name: timeout for name, timeout in cohort.get("case_timeouts", {}).items()
                         if name in selected_tests}
    requested_trace_profile = getattr(args, "trace_profile", None)
    trace_profile = requested_trace_profile or "minimal"
    required_compiler_mode = cohort.get("compiler_mode")
    if required_compiler_mode not in ("direct", "owned-resident"):
        raise ValueError(f"{args.cohort} requires an explicit sealed compiler mode")
    minimum_workers = cohort.get("minimum_compiler_workers", 1)
    if compiler_workers is None and "minimum_compiler_workers" in cohort:
        compiler_workers = minimum_workers
    if compiler_workers is not None and compiler_workers < minimum_workers:
        raise ValueError(f"{args.cohort} requires at least {minimum_workers} compiler workers")
    for name in allowances:
        required = cohort.get("required_" + name)
        if required is not None:
            if allowances[name] is not None and allowances[name] != required:
                raise ValueError(f"{args.cohort} requires {name} {required}")
            allowances[name] = required
    compiler_mode = getattr(args, "compiler_mode", None) or required_compiler_mode
    if compiler_mode != required_compiler_mode:
        raise ValueError(f"{args.cohort} requires compiler mode {required_compiler_mode}")
    if compiler_workers is not None and compiler_mode != "owned-resident":
        raise ValueError("compiler workers require the sealed owned-resident mode")
    selected_workers = (compiler_workers or 1) if compiler_mode == "owned-resident" else None
    if any(value is not None for value in allowances.values()) and compiler_mode != "owned-resident":
        raise ValueError("compiler job allowances require the sealed owned-resident mode")
    if args.jobs > cohort.get("max_jobs", args.jobs):
        raise ValueError(f"{args.cohort} permits at most {cohort['max_jobs']} test process")
    for field in ("stdlib_mode", "startup_mode"):
        required = cohort.get("required_" + field)
        if required is not None and descriptor.get(field) != required:
            raise ValueError(f"{args.cohort} requires {field} {required}")
    missing_environment = [name for name in cohort.get("required_environment", [])
                           if not descriptor.get("environment", {}).get(name)]
    if missing_environment:
        raise ValueError(f"{args.cohort} requires bundle-owned inputs: {', '.join(missing_environment)}")
    output = args.output.absolute()
    output.mkdir(parents=True, exist_ok=False, mode=0o700)
    command = [str(tools / "bin/python3"), descriptor["programs"]["runner"], descriptor["programs"]["libtest"],
               "--expected-count", str(selected_count), "--jobs", str(args.jobs), "--timeout", str(cohort["timeout"]),
               "--output-dir", str(output / "tests"), "--compiler-mode", compiler_mode]
    if compiler_workers is not None:
        command.extend(["--compiler-workers", str(compiler_workers)])
    if trace_profile is not None:
        command.extend(["--trace-profile", trace_profile])
    for name, value in allowances.items():
        if value is not None:
            command.extend(["--" + name.replace("_", "-"), str(value)])
    if trace_profile == "full" or cohort.get("retain_artifacts", False):
        command.append("--retain-artifacts")
    for name, timeout in sorted(selected_timeouts.items()):
        command.extend(["--case-timeout", f"{name}={timeout}"])
    if args.delegated_service:
        command.extend(["--delegated-service", "--service-slice", service_slice])
    command.extend(NativeRunnerResources.from_environment(descriptor["environment"]).arguments())
    for name in selected_tests:
        command.extend(["--exact", name])
    if cohort["ignored"]:
        command.append("--ignored")
    started = time.monotonic_ns()
    with (output / "runner.stdout").open("wb") as stdout, (output / "runner.stderr").open("wb") as stderr:
        result, owner_receipt = run_owned_qualification_runner(
            command, qualification_execution_environment(descriptor), stdout, stderr,
            output / "run-owner.json", args.descriptor.absolute(), descriptor, args.cohort,
        )
    record_paths = sorted((output / "tests").glob("*.json"))
    records = [json.loads(path.read_text()) for path in record_paths]
    exact = {record["test"] for record in records} == set(selected_tests)
    def case_confirmed(record):
        execution = record["execution"]
        return (record["passed"] and type(execution.get("executed_test_count")) is int
                and execution["executed_test_count"] == 1
                and execution["exit_code"] == 0
                and execution.get("startup_diagnostic_seconds") is None
                and (not cohort.get("require_confirmed_cleanup", False)
                     or all(execution.get(domain + "_cleanup_status") == "confirmed"
                            for domain in ("process", "hosted", "compiler"))))
    confirmed = exact and len(records) == selected_count and all(
        case_confirmed(record) for record in records)
    case_premises = {}
    for name, premises in cohort.get("case_premises", {}).items():
        if name not in selected_tests:
            continue
        matching = [record for record in records if record["test"] == name]
        case_premises[name] = {
            "premises": premises,
            "verified": len(matching) == 1 and case_confirmed(matching[0]),
        }
    compiler_allowance_selection_confirmed = True
    if compiler_workers is not None or any(value is not None for value in allowances.values()):
        compiler_allowance_selection_confirmed = exact and len(records) == selected_count and all(
            (record.get("execution") or {}).get("compiler_allowances") == {
                "requested_foreground_jobs": allowances["foreground_jobs"],
                "requested_preparation_jobs": allowances["preparation_jobs"], "worker_processes": selected_workers}
            for record in records)
    case_cleanup = [{
        "test": record.get("test"),
        "status": (record.get("execution") or {}).get("status"),
        "passed": record.get("passed"),
        "exit_code": (record.get("execution") or {}).get("exit_code"),
        "executed_test_count": (record.get("execution") or {}).get("executed_test_count"),
        "process_cleanup_status": (record.get("execution") or {}).get("process_cleanup_status"),
        "hosted_cleanup_status": (record.get("execution") or {}).get("hosted_cleanup_status"),
        "compiler_cleanup_status": (record.get("execution") or {}).get("compiler_cleanup_status"),
        "interrupt_signal": (record.get("execution") or {}).get("interrupt_signal"),
    } for record in records]
    cleanup_values = [row["process_cleanup_status"] for row in case_cleanup]
    if (owner_receipt.get("runner_reaped") is not True or not cleanup_values
            or any(value in (None, "unknown") for value in cleanup_values)):
        case_process_cleanup_status = "unknown"
    elif "unconfirmed" in cleanup_values:
        case_process_cleanup_status = "unconfirmed"
    elif all(value == "confirmed" for value in cleanup_values):
        case_process_cleanup_status = "confirmed"
    elif all(value == "not_started" for value in cleanup_values):
        case_process_cleanup_status = "not_started"
    elif set(cleanup_values) <= {"confirmed", "not_started"}:
        case_process_cleanup_status = "partial"
    else:
        case_process_cleanup_status = "unknown"
    behavioral_completed = (result.returncode == 0 and confirmed
                            and owner_receipt.get("runner_reaped") is True
                            and case_process_cleanup_status == "confirmed")
    measurement = {"schema": 2, "assessment": {
        "kind": "frozen_workload_timing", "status": "not_applicable",
        "reason": "cohort has no measurement scope"}}
    if "measurement_reporter" in cohort:
        measurement = analyze_harness_performance(
            descriptor, records, record_paths, cohort, behavioral_completed, args.descriptor.absolute(),
            compiler_allowance_selection_confirmed=compiler_allowance_selection_confirmed,
            requested_trace_profile=trace_profile)
        measurement.setdefault("reporter", cohort["measurement_reporter"])
    trace_selection_confirmed = exact and len(records) == selected_count and all(
        compiler_trace_selection(record.get("execution") or {}, trace_profile) for record in records)
    completed = behavioral_completed and compiler_allowance_selection_confirmed and trace_selection_confirmed
    code = result.returncode if result.returncode else int(not completed)
    execution_counts = [(record.get("execution") or {}).get("executed_test_count") for record in records]
    observed_counts = [value for value in execution_counts if type(value) is int and value >= 0]
    unknown_counts = len(execution_counts) - len(observed_counts) + max(selected_count - len(records), 0)
    report = {"schema": 2, "descriptor": str(args.descriptor.absolute()), "descriptor_sha256": sha256(args.descriptor),
              "source_oid": descriptor["source_oid"], "harness_revision": descriptor["harness_revision"],
              "profile": descriptor["profile"], "stdlib_mode": descriptor["stdlib_mode"], "cohort": args.cohort,
              "sealed_cohort": cohort, "selected_tests": selected_tests,
              "command": command, "exit_code": code, "runner_exit_code": result.returncode,
              "trace_selection_confirmed": trace_selection_confirmed,
              "scheduling": {"jobs": args.jobs, "effective_jobs": min(args.jobs, selected_count),
                             "delegated_service": args.delegated_service, "service_slice": service_slice,
                             "compiler_mode": compiler_mode, "trace_profile": trace_profile,
                             "compiler_allowances": {"requested_foreground_jobs": allowances["foreground_jobs"],
                                                     "requested_preparation_jobs": allowances["preparation_jobs"],
                                                     "worker_processes": selected_workers},
                             "timeout_seconds": cohort["timeout"], "case_timeout_seconds": selected_timeouts},
              "elapsed_ns": time.monotonic_ns() - started, "expected_count": selected_count,
              "executed_test_count": sum(observed_counts) if exact and len(records) == selected_count and not unknown_counts else None,
              "observed_executed_test_subtotal": sum(observed_counts),
              "unknown_execution_count": unknown_counts,
              "behavioral_completed": behavioral_completed,
              "case_premises": case_premises,
              "compiler_allowance_selection_confirmed": compiler_allowance_selection_confirmed,
              "measurement": measurement, "behavior_selection_completed": completed, "tests": records}
    interruption_receipts = []
    for event in owner_receipt.get("confirmed_interruptions", []):
        signal_number = event["signal"]
        interruption_receipts.append({
            "status": "interrupted",
            "signal": signal_number,
            "forwarding_status": event["forwarding_status"],
            "runner_exit_code": owner_receipt.get("runner_exit_code"),
            "runner_reaped": owner_receipt.get("runner_reaped"),
            "case_process_cleanup_status": case_process_cleanup_status,
            "case_cleanup": case_cleanup,
        })
    report["run_owner_receipt"] = str(output / "run-owner.json")
    report["runner_process"] = owner_receipt["runner"]
    report["owner_cancellation_requests"] = owner_receipt.get("cancellation_requests", [])
    report["confirmed_interruptions"] = owner_receipt.get("confirmed_interruptions", [])
    report["case_interruption_records"] = [row for row in case_cleanup if row["status"] == "interrupted"]
    owner_receipt.update(
        interruption_receipts=interruption_receipts,
        owner_cancellation_requests=owner_receipt.get("cancellation_requests", []),
        confirmed_interruptions=owner_receipt.get("confirmed_interruptions", []),
        case_cleanup=case_cleanup,
        case_process_cleanup_status=case_process_cleanup_status,
        owner_state="reaped",
    )
    publication_stage = "report_publication"
    publication_operation = "write"
    try:
        if "measurement_reporter" in cohort:
            publication_stage = "measurement_publication"
            measurement_path = output / "harness-usecase-perf-report.json"
            write_json(measurement_path, measurement)
            publication_operation = "stat"
            measurement_bytes = measurement_path.stat().st_size
            publication_operation = "hash"
            measurement_digest = sha256(measurement_path)
            report["measurement"] = {key: measurement[key] for key in
                                     ("schema", "assessment", "workload_assessment", "reporter") if key in measurement}
            report["measurement"]["observation_report"] = {
                "path": measurement_path.name, "bytes": measurement_bytes,
                "sha256": measurement_digest}
        publication_stage = "report_publication"
        publication_operation = "write"
        write_json(output / "report.json", report)
    except (OSError, ValueError, TypeError) as error:
        owner_receipt.pop("report_path", None)
        owner_receipt["owner_state"] = "failed"
        owner_receipt[publication_stage] = {
            "status": "failed", "operation": publication_operation,
            "error": f"{type(error).__name__}: {error}"}
        signal_owner = _active_qualification_signal_owner
        if signal_owner is not None:
            signal_owner.phase = "failed"
        try:
            write_private_json(output / "run-owner.json", owner_receipt)
        except OSError:
            pass
        return result.returncode if result.returncode else 1
    owner_receipt["report_path"] = str(output / "report.json")
    owner_receipt["owner_state"] = "published"
    signal_owner = _active_qualification_signal_owner
    if signal_owner is not None:
        signal_owner.phase = "published"
    try:
        write_private_json(output / "run-owner.json", owner_receipt)
    except OSError as error:
        owner_receipt["owner_state"] = "failed"
        owner_receipt["receipt_publication"] = {
            "status": "failed", "error": f"{type(error).__name__}: {error}"}
        return result.returncode if result.returncode else 1
    return code


def read_measurement(report_path: Path) -> dict:
    """Read the exact owner-issued sidecar; schema1 is not a measurement claim."""
    report_path = Path(report_path)
    report = json.loads(report_path.read_bytes())
    if type(report.get("schema")) is not int or report["schema"] != 2:
        raise ValueError("historical cohort schema is unassessed")
    measurement = report["measurement"]
    reference = measurement.get("observation_report")
    if reference is None:
        if measurement.get("assessment", {}).get("status") == "not_applicable":
            return measurement
        raise ValueError("measurement has no observation reference")
    path = report_path.parent / reference["path"]
    data = path.read_bytes()
    if len(data) != reference["bytes"] or hashlib.sha256(data).hexdigest() != reference["sha256"]:
        raise ValueError("measurement observation identity mismatch")
    observation = json.loads(data)
    if type(observation.get("schema")) is not int or observation["schema"] != 2:
        raise ValueError("historical observation schema is unassessed")
    for key in ("assessment", "workload_assessment"):
        if observation.get(key) != measurement.get(key):
            raise ValueError(f"measurement {key} differs from its observation")
    return observation


def analyze_harness_performance(descriptor, records, record_paths, cohort, behavioral_completed, descriptor_path,
                                compiler_allowance_selection_confirmed=True, requested_trace_profile=None):
    def unavailable(reason, *, unassessed=False, **facts):
        execution = (records[0].get("execution") or {}) if len(records) == 1 else {}
        failed = (type(execution.get("exit_code")) is int and execution["exit_code"] != 0
                  or execution.get("status") in ("timeout", "interrupted", "spawn_failed", "launch_identity_failed", "runner_failed")
                  or len(records) == 1 and records[0].get("passed") is False
                     and type(execution.get("executed_test_count")) is int)
        status = ("failed_workload_diagnostics" if failed else "unassessed" if unassessed
                  else "insufficient_observations")
        return {"schema": 2, "assessment": {
            "kind": "frozen_workload_timing",
            "status": status, "reason": reason},
            "workload_assessment": {"kind": "workload_timing", "status": status, "reason": reason},
            "reporter": cohort["measurement_reporter"], **facts}

    if len(records) != 1:
        return unavailable("performance report requires exactly one retained runner record",
                           runner_record_count=len(records))
    if len(record_paths) != 1:
        return unavailable("performance report requires exactly one retained runner record path",
                           runner_record_path_count=len(record_paths))
    runner_record_path = record_paths[0]
    reporter_path = Path(programs(Path(descriptor["bundle_root"]))["harness_perf_reporter"])
    if not reporter_path.is_file():
        return unavailable("frozen bundle is missing its Harness performance reporter")
    spec = importlib.util.spec_from_file_location("frozen_harness_usecase_perf_report", reporter_path)
    if spec is None or spec.loader is None:
        return unavailable("frozen Harness performance reporter could not be loaded")
    reporter = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(reporter)
    try:
        report = reporter.analyze(runner_record_path)
        if not isinstance(report, dict) or type(report.get("schema")) is not int or report["schema"] != 2:
            return unavailable("historical observation schema is unassessed", unassessed=True)
        if (not callable(getattr(reporter, "claim_assessment", None))
                or not hasattr(getattr(reporter, "ClaimKind", None), "WORKLOAD_TIMING")
                or not all(hasattr(getattr(reporter, "AssessmentStatus", None), name)
                           for name in ("UNASSESSED", "DIAGNOSTICS", "QUALIFIED", "INSUFFICIENT"))):
            return unavailable("reporter claim API is unassessed", unassessed=True)
        source_assessment = reporter.claim_assessment(report, reporter.ClaimKind.WORKLOAD_TIMING)
        if source_assessment["status"] == reporter.AssessmentStatus.UNASSESSED.value:
            return unavailable("historical observation schema is unassessed", unassessed=True)
    except (OSError, ValueError, TypeError, KeyError) as error:
        return unavailable(f"Harness performance evidence was rejected: {error}",
                           runner_record=str(runner_record_path))
    record = records[0]
    execution = record.get("execution") or {}
    phase_env = report.get("environment") or {}
    observed_deployment = report.get("environment", {}).get("deployment") or {}
    expected_entry = descriptor.get("environment", {}).get("TIDEPOOL_PREPARED_ROOT_ENTRY")
    required_profile_inputs = ("TIDEPOOL_COMPILER_MODULES", "TIDEPOOL_PREPARED_ROOT_ENTRY",
                               "TIDEPOOL_COMPILER_DEPLOYMENT")
    observed_input_mismatches = [name for name in required_profile_inputs
                                 if descriptor.get("environment", {}).get(name) is None
                                 or str(descriptor["environment"][name]) != str(observed_deployment.get(name))]
    phase_entry = observed_deployment.get("TIDEPOOL_PREPARED_ROOT_ENTRY")
    prepared_match = (phase_env.get("prepared_root_entry_supplied") is True
                      and expected_entry is not None and str(expected_entry) == str(phase_entry))
    coverage = report.get("phase_coverage") or {}
    expected_workload = cohort.get("workload_cohort")
    expected_roster = reporter.KNOWN_ROSTERS.get(expected_workload)
    workload_matches = (expected_roster is not None and coverage.get("cohort") == expected_workload
                        and coverage.get("expected_order") == list(expected_roster))
    prerequisites = {
        **source_assessment["prerequisites"],
        "trace_profile_selection_matches_owner": requested_trace_profile in ("full", "minimal")
                                                 and execution.get("trace_profile") == requested_trace_profile,
        "workload_contract_matches_selected_cohort": workload_matches,
        "selected_workspace_route_consumed": (cohort.get("required_workspace_route") is None or (
            (report.get("workspace_route") or {}).get("selected") == cohort["required_workspace_route"]
            and (report.get("workspace_route") or {}).get("verified") is True)),
        "whole_case_wall_complete": (cohort.get("required_workspace_route") is None
                                    or (report.get("whole_case_wall") or {}).get("status") == "complete"),
        "resident_compiler_mode_matches_cohort": source_assessment["prerequisites"]["resident_compiler_mode_matches_cohort"]
                                                 and execution.get("compiler_mode") == cohort.get("compiler_mode"),
        "counted_behavior_passed": source_assessment["prerequisites"]["counted_behavior_passed"]
                                  and behavioral_completed,
        "prepared_frozen_root_entry_matches_descriptor": prepared_match,
        "frozen_native_inputs_match_descriptor": not observed_input_mismatches,
        "compiler_allowance_selection_confirmed": compiler_allowance_selection_confirmed,
    }
    complete = all(prerequisites.values())
    source_status = source_assessment["status"]
    status = (reporter.AssessmentStatus.DIAGNOSTICS
              if source_status == reporter.AssessmentStatus.DIAGNOSTICS.value else
              reporter.AssessmentStatus.QUALIFIED if complete else reporter.AssessmentStatus.INSUFFICIENT)
    report["workload_assessment"] = source_assessment
    report["assessment"] = {"kind": reporter.ClaimKind.FROZEN_WORKLOAD_TIMING.value,
                            "status": status.value, "scope": expected_workload,
                            "prerequisites": prerequisites}
    report["reporter"] = str(reporter_path)
    report["qualification"] = {
        "descriptor": str(descriptor_path), "descriptor_sha256": sha256(descriptor_path),
        "source_oid": descriptor["source_oid"], "harness_revision": descriptor["harness_revision"],
        "profile": descriptor["profile"], "stdlib_mode": descriptor["stdlib_mode"],
        "requested_trace_profile": requested_trace_profile,
        "startup_mode": descriptor["startup_mode"], "runner_record": str(runner_record_path),
        "runner_record_sha256": sha256(runner_record_path),
        "observed_input_mismatches": observed_input_mismatches,
    }
    return report


class NativeExecution:
    """One actual host child selected and recorded by the frozen owner."""
    def __init__(self, path, descriptor, command, process, started_ns, descriptor_sha256):
        self.path, self.descriptor, self.command = path, descriptor, command
        self.process, self.started_ns = process, started_ns
        self.descriptor_sha256 = descriptor_sha256

    def record(self, report: Path) -> None:
        write_json(report, {
            "schema": 1, "descriptor_sha256": self.descriptor_sha256, "command": self.command,
            "source_oid": self.descriptor["source_oid"], "harness_revision": self.descriptor["harness_revision"],
            "profile": self.descriptor["profile"], "stdlib_mode": self.descriptor["stdlib_mode"],
            "process_execution_count": 1, "executed_test_count": None,
            "exit_code": self.process.returncode, "elapsed_ns": time.monotonic_ns() - self.started_ns,
        })

def launch_execution(path: Path, arguments: list[str], *, stdout=None, stderr=None,
                     cache_root: Path | None = None) -> NativeExecution:
    """Expose the same verified operation to CLI and asynchronous observers."""
    path = path.absolute()
    descriptor = verify(path)
    if not arguments or any(flag in arguments for flag in ("--help", "-h", "--version", "-V")):
        raise ValueError("live execution requires an actual package operation")
    command = [descriptor["programs"]["host"], *arguments]
    environment = execution_environment(descriptor)
    if cache_root is not None:
        environment["XDG_CACHE_HOME"] = str(cache_root.resolve(strict=True))
    admitted_digest = sha256(path)
    started = time.monotonic_ns()
    process = subprocess.Popen(command, env=environment, stdout=stdout, stderr=stderr)
    return NativeExecution(path, descriptor, command, process, started, admitted_digest)


def run_catalog_gate(args) -> int:
    path = args.descriptor.absolute()
    descriptor = verify(path)
    if descriptor["stdlib_mode"] != "catalog-backed":
        raise ValueError("catalog gate requires the qualified native catalog mode")
    output = args.output.absolute()
    if output != output.resolve():
        raise ValueError("catalog gate requires a canonical evidence directory")
    output.mkdir(parents=True, exist_ok=False, mode=0o700)
    root = Path(descriptor["bundle_root"])
    tools = Path(descriptor["external_inputs"]["runtime_tools"]["path"])
    command = [str(tools / "bin/bash"), str(root / "share/exomonad/packaged-catalog-consumer.sh"),
               str(path), str(tools / "bin/bwrap"), str(output), str(tools / "bin/python3")]
    admitted_digest = sha256(path)
    started = time.monotonic_ns()
    result = subprocess.run(command, env=qualification_execution_environment(descriptor), check=False)
    records = [json.loads(record.read_text()) for record in sorted((output / "tests").glob("*.json"))]
    completed = (result.returncode == 0 and len(records) == 1 and records[0].get("test") == CATALOG_TEST
                 and records[0].get("passed") is True
                 and records[0].get("execution", {}).get("executed_test_count") == 1
                 and records[0].get("execution", {}).get("exit_code") == 0)
    counts = [record.get("execution", {}).get("executed_test_count") for record in records]
    executed_count = sum(counts) if all(type(count) is int and count >= 0 for count in counts) else None
    write_json(output / "report.json", {
        "schema": 1, "kind": "native-catalog-gate", "descriptor": str(path),
        "descriptor_sha256": admitted_digest, "bundle_root": str(root),
        "source_oid": descriptor["source_oid"], "harness_revision": descriptor["harness_revision"],
        "profile": descriptor["profile"], "stdlib_mode": descriptor["stdlib_mode"],
        "native_catalog": descriptor["native_catalog"], "command": command,
        "selected_test_count": 1,
        "executed_test_count": executed_count,
        "exit_code": result.returncode, "completed": completed,
        "elapsed_ns": time.monotonic_ns() - started, "tests": records,
    })
    return 0 if completed else (result.returncode or 1)


def main(argv=None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    package_declaration = commands.add_parser("declare-compiler-service-source")
    for key in ("frontend", "worker", "ghc-libdir", "runtime-tools", "output"):
        package_declaration.add_argument("--" + key, required=True, type=Path)
    package_declaration.add_argument("--profile", required=True, choices=("fast-dev", "debug", "production"))
    package_acquire = commands.add_parser("acquire-compiler-service-source")
    package_acquire.add_argument("--record", required=True, type=Path)
    package_acquire.add_argument("--owner-directory", required=True, type=Path)
    package_acquire.add_argument("--attempt", required=True, type=Path)
    package_acquire.add_argument("--attempt-sha256", required=True)
    for key in ("record-sha256", "source-id", "profile-id", "service-epoch"):
        package_acquire.add_argument("--" + key, required=True)
    package_release = commands.add_parser("release-compiler-service-source")
    for key in ("receipt", "complete-retirement"):
        package_release.add_argument("--" + key, required=True, type=Path)
    package_release.add_argument("--receipt-sha256", required=True)
    partial_settle = commands.add_parser("settle-compiler-service-attempt")
    for key in ("record", "owner-directory", "attempt", "provider-outcome", "complete-retirement"):
        partial_settle.add_argument("--" + key, required=True, type=Path)
    for key in ("record-sha256", "source-id", "profile-id", "service-epoch", "attempt-sha256", "provider-outcome-sha256"):
        partial_settle.add_argument("--" + key, required=True)
    snapshot = commands.add_parser("snapshot-sources")
    for key in ("sources", "effects", "jev-sources", "cohort", "root-entry-source", "workbench-entry-source", "async-workbench-entry-source", "output"):
        snapshot.add_argument("--" + key, required=True, type=Path)
    retained = commands.add_parser("retain-sources")
    for key in ("snapshot", "output", "runtime-tools"):
        retained.add_argument("--" + key, required=True, type=Path)
    selected = commands.add_parser("select-sources")
    for key in ("record", "snapshot", "runtime-tools"):
        selected.add_argument("--" + key, required=True, type=Path)
    producer_inputs = ("snapshot", "source-root", "declared-source-root", "retention-record", "retention-record-origin", "runtime-tools", "producer", "frontend", "worker", "compiler-service", "ghc-libdir", "output")
    for name in ("build-catalog", "inspect-catalog", "build-root-entry", "build-builtin-entry"):
        catalog = commands.add_parser(name)
        for key in producer_inputs:
            catalog.add_argument("--" + key, required=True, type=Path)
        catalog.add_argument("--invocation-output", type=Path,
                             help="declared invocation evidence output (default: OUTPUT.invocation)")
        if name == "build-builtin-entry":
            catalog.add_argument("--entry-name", required=True, choices=tuple(BUILTIN_ENTRY_SOURCES))
        if name == "inspect-catalog":
            catalog.add_argument("--timeout", required=True, type=int,
                                 help="producer wall limit in seconds (600–1800)")
    gate = commands.add_parser("catalog-gate")
    gate.add_argument("descriptor", type=Path)
    gate.add_argument("--output", type=Path, required=True)
    stage = commands.add_parser("assemble")
    stage.add_argument("--catalog", type=Path)
    stage.add_argument("--root-entry", type=Path)
    stage.add_argument("--workbench-entry", type=Path)
    stage.add_argument("--async-workbench-entry", type=Path)
    for key in ("output", "host", "view-helper", "frontend", "worker", "libtest", "rustc", "cc", "build-sources", "workspace-gitlink", "workspace-git-bundle", "sources", "assets", "libraries", "harness-revision", "runtime-tools", "ghc-libdir", "entrypoint-template", "test-fixtures", "fixture-manifest", "recipe-workspace", "browser-driver"):
        stage.add_argument("--" + key, required=True, type=Path)
    stage.add_argument("--profile", required=True, choices=("fast-dev", "debug", "production"))
    frozen = commands.add_parser("freeze")
    for key in ("bundle", "output", "source-root", "browser-node", "playwright-browsers", "build-log", "build-commands"):
        frozen.add_argument("--" + key, required=True, type=Path)
    frozen.add_argument("--expect-profile", required=True, choices=("fast-dev", "debug", "production"))
    checked = commands.add_parser("verify")
    checked.add_argument("descriptor", type=Path)
    environment = commands.add_parser("environment")
    environment.add_argument("descriptor", type=Path)
    environment.add_argument("--shell", action="store_true")
    run = commands.add_parser("run")
    run.add_argument("descriptor", type=Path)
    run.add_argument("--cohort", required=True, choices=tuple(cohorts()))
    run.add_argument("--exact-test", action="append",
                     help="repeat to select exact members of the sealed cohort (default: all)")
    run.add_argument("--output", required=True, type=Path)
    run.add_argument("--jobs", type=int, default=1,
                     help="maximum concurrent test processes (default: 1)")
    for flag in ("foreground-jobs", "preparation-jobs"):
        run.add_argument("--" + flag, type=int,
                         help="positive per-request compiler allowance; independent of --jobs")
    run.add_argument("--compiler-workers", type=int,
                     help="positive resident compiler worker count; independent of --jobs")
    run.add_argument("--compiler-mode", choices=("direct", "owned-resident"),
                     help="isolated per-case compiler lifecycle (default: cohort selection)")
    run.add_argument("--trace-profile", choices=("full", "minimal"),
                     help="select full attribution or minimal overhead-control capture")
    run.add_argument("--delegated-service", action="store_true",
                     help="run each test in the isolated runner's delegated user service")
    run.add_argument("--service-slice",
                     help="delegated user service slice (default: app.slice)")
    live = commands.add_parser("exec")
    live.add_argument("descriptor", type=Path)
    live.add_argument("--report", required=True, type=Path)
    live.add_argument("arguments", nargs=argparse.REMAINDER)
    cancel = commands.add_parser("cancel")
    cancel.add_argument("receipt", type=Path,
                         help="private run-owner.json from the running qualification")
    args = parser.parse_args(argv)
    try:
        if args.command == "declare-compiler-service-source":
            print(declare_compiler_service_source(args))
        elif args.command == "acquire-compiler-service-source":
            sys.stdout.buffer.write(acquire_compiler_service_source(args))
        elif args.command == "settle-compiler-service-attempt":
            print(settle_compiler_service_attempt(args))
        elif args.command == "release-compiler-service-source":
            print(release_compiler_service_source(args))
        elif args.command == "snapshot-sources":
            snapshot_catalog_sources(args)
        elif args.command == "retain-sources":
            print(retain_catalog_sources(args))
        elif args.command == "select-sources":
            print(verify_retained_catalog_sources(args.record, args.snapshot, nix_path(args.runtime_tools)))
        elif args.command == "build-catalog":
            build_native_catalog(args)
        elif args.command in ("build-root-entry", "build-builtin-entry"):
            build_native_root_entry(args)
        elif args.command == "inspect-catalog":
            print(inspect_native_catalog(args))
        elif args.command == "catalog-gate":
            return run_catalog_gate(args)
        elif args.command == "assemble":
            assemble(args)
        elif args.command == "freeze":
            print(freeze(args))
        elif args.command == "verify":
            verify(args.descriptor.absolute())
        elif args.command == "environment":
            descriptor = verify(args.descriptor.absolute())
            selected = dict(descriptor["environment"])
            selected.update(TIDEPOOL_NATIVE_LIBTEST=descriptor["programs"]["libtest"],
                            TIDEPOOL_NATIVE_DESCRIPTOR=str(args.descriptor.absolute()))
            if args.shell:
                print("unset " + " ".join(UNSET_ENVIRONMENT))
                for key, value in sorted(selected.items()):
                    print("export " + key + "=" + shlex.quote(value))
            else:
                print(json.dumps({"set": selected, "unset": UNSET_ENVIRONMENT}, sort_keys=True))
        elif args.command == "run":
            return run_cohort(args)
        elif args.command == "cancel":
            print(cancel_qualification(args.receipt))
            return 0
        elif args.command == "exec":
            arguments = args.arguments[1:] if args.arguments[:1] == ["--"] else args.arguments
            execution = launch_execution(args.descriptor, arguments)
            try:
                return execution.process.wait()
            except BaseException:
                if execution.process.poll() is None:
                    execution.process.kill()
                execution.process.wait(timeout=5)
                raise
            finally:
                execution.record(args.report)
        return 0
    except (ValueError, OSError, KeyError, subprocess.SubprocessError) as error:
        print(f"native qualification failed: {error}", file=sys.stderr)
        for note in getattr(error, "__notes__", ()):
            print(note, file=sys.stderr)
        if isinstance(error.__cause__, BaseExceptionGroup):
            for secondary in error.__cause__.exceptions:
                notes = "; ".join(getattr(secondary, "__notes__", ()))
                print(f"secondary failure ({notes or type(secondary).__name__}): {secondary}",
                      file=sys.stderr)
        return 1


def cli_entrypoint(argv=None) -> None:
    """Run the CLI and retain its signal lease through interpreter exit."""
    cli_args = sys.argv[1:] if argv is None else argv
    if cli_args[:1] == ["run"]:
        owner = _acquire_qualification_signal_owner()
        try:
            exit_code = main(cli_args)
        except BaseException:
            _release_qualification_signal_owner(owner)
            raise
        # The process owns this final lease until interpreter shutdown. Its
        # installed handler remains inert after reap and catches late TERM.
        atexit.register(owner.persist_dirty)
        raise SystemExit(exit_code)
    raise SystemExit(main(cli_args))


if __name__ == "__main__":
    cli_entrypoint()
