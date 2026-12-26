set shell := ["bash", "-euo", "pipefail", "-c"]

# Override explicitly with `just --set native_profile production test ...`.
native_profile := "fast-dev"

# Buck actions use configured, materialized Nix tools; resource admission is external.
default:
    @just --list

# Check production Rust metadata. Give exact target labels to include test binaries.
[positional-arguments]
check *packages_or_labels:
    @python3 -B scripts/native-workflow.py --profile {{quote(native_profile)}} check "$@"

# Build artifacts for a package or named Buck targets.
[positional-arguments]
build +packages_or_labels:
    @python3 -B scripts/native-workflow.py --profile {{quote(native_profile)}} build "$@"

# Link the selected test binaries without starting any tests.
[positional-arguments]
compile-tests *packages_or_labels:
    @python3 -B scripts/native-workflow.py --profile {{quote(native_profile)}} compile-tests "$@"

# List targets in a package or discover cases in a test target.
[positional-arguments]
tests package_or_label:
    @python3 -B scripts/native-workflow.py --profile {{quote(native_profile)}} tests "$1"

# Run ordinary suites in a package, or select a target and optional exact cases.
[positional-arguments]
test package_or_label *args:
    @python3 -B scripts/native-workflow.py --profile {{quote(native_profile)}} test "$@"

# Compare authored Rust declarations with locked Cargo metadata.
check-graph:
    @bash scripts/dev-shell.sh env CARGO_NET_OFFLINE=true python3 -B scripts/check-rust-graph.py

[positional-arguments]
lint *packages_or_labels:
    @python3 -B scripts/native-workflow.py --profile {{quote(native_profile)}} lint "$@"

# Retain activation compiler traces in a caller-owned, invocation-specific directory.
[positional-arguments]
activation-input-perf-trace output_dir:
    swarm-build env TIDEPOOL_KEEP_TEST_LOGS=1 TIDEPOOL_TIMING=1 python3 scripts/native-workflow.py --profile {{quote(native_profile)}} test //tidepool/runtime:tidepool_runtime_owned_tests --exact session::resident::activation_input_tests::activation_preview_keeps_original_display_with_retained_prefix_and_refuses_explicit_heap_inputs --exact session::resident::activation_input_tests::shared_request_site_composes_but_demands_unique_original_preview_context --exact session::resident::activation_input_tests::activation_function_input_preserves_value_across_repeated_checked_mounts --expected-count 3 --jobs 1 --timeout 600 --output-dir {{quote(output_dir)}} --retain-artifacts --trace-profile full

quick:
    python3 scripts/native-workflow.py --profile {{quote(native_profile)}} quick

[positional-arguments]
fixtures-check *cohorts:
    python3 scripts/native-workflow.py --profile {{quote(native_profile)}} fixtures-check "$@"

probe-opacity-check:
    bash scripts/buck2-run.sh build --local-only -c remote.enabled=false -c {{quote("tidepool.profile=" + native_profile)}} //bridge/haskell:probe_opacity

# Broad integration gate; use focused targets during ordinary development.
verify: check-graph test-workflow-scripts
    python3 scripts/native-workflow.py --profile {{quote(native_profile)}} verify

test-compiler-reports:
    bash scripts/buck2-run.sh test --local-only -c remote.enabled=false -c {{quote("tidepool.profile=" + native_profile)}} //scripts:compiler_reuse_report_tests

test-toolchain-scripts:
    bash scripts/buck2-run.sh test --local-only -c remote.enabled=false -c {{quote("tidepool.profile=" + native_profile)}} //scripts:toolchain_script_tests

test-workflow-scripts:
    bash scripts/buck2-run.sh test --local-only -c remote.enabled=false -c {{quote("tidepool.profile=" + native_profile)}} //scripts:native_workflow_tests //scripts:native_runner_tests //scripts:buck_cache_gate_tests //build/rust:proptest_persistence_tests //build/rust:configured_service_refusal_tests

# Local runtime inputs and the run-owned compiler source share one package owner.
exomonad-build: (build "//build/package:local_runtime")

[positional-arguments]
exomonad-run *args:
    bash scripts/buck2-run.sh run --local-only -c remote.enabled=false -c {{quote("tidepool.profile=" + native_profile)}} //build/package:local_runtime -- "$@"

[positional-arguments]
exomonad-init *args:
    bash scripts/buck2-run.sh run --local-only -c remote.enabled=false -c {{quote("tidepool.profile=" + native_profile)}} //build/package:local_runtime -- init "$@"


# Only the actual test child enters the delegated service; Buck stays outside it.
[positional-arguments]
test-command-resources-delegated output:
    bash exomonad/scripts/test-command-resources-delegated.sh "$1"
