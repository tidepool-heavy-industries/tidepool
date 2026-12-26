load(":checks.bzl", "rust_checks")
load("//build/rust:executable-companions.bzl", "executable_companions")
load("@prelude//:rules.bzl", "rust_binary", "rust_library", "sh_test")
load("//build:native_profile.bzl", "rust_optimization_flags", "rust_optimization_level", "generated_rust_optimization_level", "rust_incremental_enabled")
load(":test_source_participation.bzl", "test_source_requirements")

def _common(name, package_name, package_dir, version, env, rustc_flags, is_library = False, compiler_policy = None):
    manifest_env = {
        "CARGO_MANIFEST_DIR": package_dir,
        "CARGO_PKG_NAME": package_name,
        "CARGO_PKG_VERSION": version,
    }
    manifest_env.update(env)
    opt = rust_optimization_level(package_name, is_library) if compiler_policy == None else generated_rust_optimization_level(compiler_policy)
    return (manifest_env, rust_optimization_flags(opt, rustc_flags))

def tidepool_rust_library(name, package_name, package_dir, version, env = {}, rustc_flags = [], **kwargs):
    compiler_env, flags = _common(name, package_name, package_dir, version, env, rustc_flags, is_library = True)
    rust_checks(name, kwargs.get("srcs_filegroup"), kwargs.get("visibility", []), library = True)
    rust_library(
        labels = ["tidepool_library"],
        name = name,
        env = compiler_env,
        rustc_flags = flags,
        incremental_enabled = rust_incremental_enabled(package_name, name, is_library = True),
        **kwargs
    )

def tidepool_rust_binary(name, package_name, package_dir, version, env = {}, rustc_flags = [], required_test_modules = [], test_fixtures = [], compiler_policy = None, helper = False, **kwargs):
    compiler_env, flags = _common(name, package_name, package_dir, version, env, rustc_flags, compiler_policy = compiler_policy)
    if "--test" in rustc_flags:
        compiler_env = _test_regression_environment(compiler_env, package_dir, name)
        compiler_env = _test_source_environment(compiler_env, name, package_name, package_dir, required_test_modules, test_fixtures)
    rust_checks(name, kwargs.get("srcs_filegroup"), kwargs.get("visibility", []))
    rust_binary(
        labels = ["tidepool_helper" if helper else ("tidepool_test_binary" if "--test" in rustc_flags else "tidepool_binary")],
        name = name,
        env = compiler_env,
        rustc_flags = flags,
        incremental_enabled = rust_incremental_enabled(package_name, name, is_test = "--test" in rustc_flags),
        **kwargs
    )

def _test_environment(env, haskell_worker):
    env = dict(env)
    if haskell_worker:
        ghc_bin = read_root_config("nix", "ghc_bin")
        ghc_libdir = read_root_config("nix", "ghc_libdir")
        if not ghc_bin or not ghc_libdir:
            fail("configure Buck with the pinned Nix GHC before building a Haskell-worker test")
        env["TIDEPOOL_GHC_LIBDIR"] = ghc_libdir
        # Execution targets may supply a declared command directory. Compiler
        # entrypoints and libdir are separate inputs; retain the command selection.
        env.setdefault("PATH", read_root_config("nix", "action_path") + ":" + ghc_bin)
    return env

def _test_regression_environment(env, package_dir, name):
    env = dict(env)
    if "TIDEPOOL_PROPTEST_REGRESSIONS" in env:
        fail("native regression path is owned by its declared test target")
    # Buck may replace Cargo's manifest directory with the source projection.
    # Retain replay seeds beside the declared package, outside that artifact.
    env["TIDEPOOL_PROPTEST_REGRESSIONS"] = package_dir + "/proptest-regressions/" + name + ".txt"
    return env

def _test_source_environment(env, name, package_name, package_dir, modules, fixtures):
    env = dict(env)
    if "TIDEPOOL_TEST_SOURCE_REQUIREMENTS" in env:
        fail("test source obligations are owned by the declared test target")
    manifest = name + "_source_requirements"
    test_source_requirements(
        name = manifest,
        package = package_name,
        package_dir = package_dir,
        modules = modules,
        fixtures = fixtures,
    )
    env["TIDEPOOL_TEST_SOURCE_REQUIREMENTS"] = "$(location :" + manifest + ")"
    return env

def tidepool_rust_test_cases(name, binary, aliases = {}, disposition = "ordinary", grouped = False, **kwargs):
    """Test selections share their owner's binary, inputs, and process policy."""
    if disposition not in ("ordinary", "manual_measurement", "support_process"):
        fail("unknown test disposition: " + disposition)
    for label, names in aliases.items():
        if not names:
            fail("empty test alias: " + label)
        if len(names) != len(set(names)):
            fail("duplicate test name in alias: " + label)
    if grouped:
        if (disposition != "ordinary" or kwargs.get("execution_contract") or
            kwargs.get("execution_family") or kwargs.get("resources") or
            kwargs.get("resource_env") or kwargs.get("companion_executables") or
            kwargs.get("haskell_worker") or kwargs.get("ignored") or
            kwargs.get("run_env") or kwargs.get("exact_tests")):
            fail("grouped libtest requires a self-contained ordinary suite")
        if kwargs.get("expected_count") != None:
            fail("grouped libtest counts come from discovery or exact names")
        for label, names in [(name, [])] + list(aliases.items()):
            args = ["$(location " + binary + ")"]
            jobs = kwargs.get("jobs")
            timeout = kwargs.get("timeout", 300)
            deadline = kwargs.get("test_rule_timeout_ms")
            if names and jobs == None:
                jobs, timeout, deadline = 1, 600, 14400000
            if timeout <= 0 or (jobs != None and jobs <= 0) or (deadline != None and deadline <= 0):
                fail("grouped libtest requires positive jobs and timeouts")
            args.extend(["--declared-timeout", str(timeout)])
            if jobs != None:
                args.extend(["--declared-jobs", str(jobs)])
            for case in names:
                args.extend(["--declared-exact", case])
            sh_test(
                name = label,
                labels = ["tidepool_alias" if names else "tidepool_ordinary", "test_binary=" + binary],
                test = "//build/rust:pure_libtest",
                test_rule_timeout_ms = deadline,
                args = args,
                env = kwargs.get("env", {}),
                visibility = kwargs.get("visibility", []),
            )
        return
    if not kwargs.get("execution_contract"):
        fail("isolated suites require a declared family contract")
    if kwargs.get("execution_family") == None:
        # A heterogeneous binary may be built directly, but only its named
        # families describe the resources required for execution.
        if aliases:
            fail("a mixed suite requires a family for each alias")
        return
    _isolated_cases(name = name, binary = binary, labels = ["tidepool_" + disposition], **kwargs)
    for label, names in aliases.items():
        options = dict(kwargs)
        options.update({"exact_tests": names, "expected_count": len(names)})
        if options.get("jobs") == None:
            options.update({"jobs": 1, "timeout": 600, "test_rule_timeout_ms": 14400000})
        _isolated_cases(name = label, binary = binary, labels = ["tidepool_alias"], **options)

def _isolated_cases(
        labels,
        name,
        binary,
        exact_tests = [],
        expected_count = None,
        ignored = False,
        execution_contract = None,
        execution_family = None,
        timeout = 300,
        jobs = None,
        env = {},
        resource_env = {},
        resources = [],
        haskell_worker = False,
        companion_executables = {},
        run_env = {},
        test_rule_timeout_ms = None,
        visibility = []):
    """Wrap a shared Rust libtest binary in a counted, process-isolated sh_test."""
    if exact_tests and expected_count == None:
        fail("expected_count is required when exact_tests is set")
    if exact_tests and len(exact_tests) != len(set(exact_tests)):
        fail("exact_tests must not contain duplicate names")
    if exact_tests and len(exact_tests) != expected_count:
        fail("expected_count must match the number of exact_tests")
    if expected_count != None and expected_count <= 0:
        fail("expected_count must be positive")
    if timeout <= 0:
        fail("timeout must be positive")
    if jobs != None and jobs <= 0:
        fail("jobs must be positive")
    labels = labels + ["test_binary=" + binary]
    if companion_executables:
        executable_companions(
            name = name + "_execution",
            executable = binary,
            companions = companion_executables,
        )
        binary = ":" + name + "_execution"
    args = ["$(location " + binary + ")", "--timeout", str(timeout)]
    runtime_env = dict(env)
    resource_env = dict(resource_env)
    if execution_contract == None:
        fail("native test execution requires a declared family contract")
    args.extend(["--execution-contract", "$(location " + execution_contract + ")"])
    if execution_family != None:
        args.extend(["--execution-family", execution_family])
    # The counted runner owns delegated admission and cleanup. These tools are
    # execution resources even when the shared libtest binary needs no host CLI.
    for key, executable in {
        "TIDEPOOL_TEST_SYSTEMD_RUN": "systemd-run",
        "TIDEPOOL_TEST_SYSTEMCTL": "systemctl",
    }.items():
        if key in runtime_env or key in resource_env:
            fail("delegated runner tools are owned by tidepool_rust_test_cases: " + key)
        resource_env[key] = "$(location toolchains//:exomonad_runtime_tools)/bin/" + executable
    resources = list(resources) + [execution_contract]
    if "toolchains//:exomonad_runtime_tools" not in resources:
        resources.append("toolchains//:exomonad_runtime_tools")
    for key, path in resource_env.items():
        if key in runtime_env:
            fail("resource_env must not duplicate ordinary env: " + key)
        # A required caller path is bound by the runner's explicit input option.
        # Omitting the value never turns the declared resource into an optional input.
        if path != None:
            runtime_env[key] = path
        args.extend(["--resource-env", key])
    if jobs != None:
        args.extend(["--jobs", str(jobs)])
    for test in exact_tests:
        args.extend(["--declared-exact", test])
    if expected_count != None:
        args.extend(["--declared-count", str(expected_count)])
    if ignored:
        args.append("--ignored")
    sh_test_kwargs = {
        "name": name,
        "labels": labels,
        "test": "//build/rust:isolated_libtest",
        "args": args,
        "env": _test_environment(runtime_env, haskell_worker),
        "run_env": run_env,
        "resources": resources,
        "visibility": visibility,
    }
    if test_rule_timeout_ms != None:
        sh_test_kwargs["test_rule_timeout_ms"] = test_rule_timeout_ms
    sh_test(
        **sh_test_kwargs
    )


def tidepool_rust_test(
        name,
        package_name,
        package_dir,
        version,
        env = {},
        resource_env = {},
        grouped = False,
        aliases = {},
        disposition = "ordinary",
        compile_env = {},
        rustc_flags = [],
        required_test_modules = [],
        test_fixtures = [],
        haskell_worker = False,
        exact_tests = [],
        expected_count = None,
        ignored = False,
        execution_contract = None,
        execution_family = None,
        timeout = 300,
        jobs = None,
        resources = [],
        companion_executables = {},
        run_env = {},
        test_rule_timeout_ms = None,
        **kwargs):
    # Runtime resources stay out of the compile action: changing a prepared
    # fixture rebuilds its producer and test execution without relinking Rust.
    compiler_env, flags = _common(name, package_name, package_dir, version, compile_env, rustc_flags)
    compiler_env = _test_regression_environment(compiler_env, package_dir, name)
    compiler_env = _test_source_environment(compiler_env, name, package_name, package_dir, required_test_modules, test_fixtures)
    runtime_env, _flags = _common(name, package_name, package_dir, version, env, rustc_flags)
    rust_checks(name + "_binary", kwargs.get("srcs_filegroup"), kwargs.get("visibility", []))
    rust_binary(
        labels = ["tidepool_test_binary"],
        name = name + "_binary",
        env = compiler_env,
        rustc_flags = flags + ["--test"],
        incremental_enabled = rust_incremental_enabled(package_name, name, is_test = True),
        **kwargs
    )
    tidepool_rust_test_cases(
        name = name,
        binary = ":" + name + "_binary",
        aliases = aliases,
        disposition = disposition,
        grouped = grouped,
        exact_tests = exact_tests,
        expected_count = expected_count,
        ignored = ignored,
        execution_contract = execution_contract,
        execution_family = execution_family,
        timeout = timeout,
        jobs = jobs,
        env = runtime_env,
        resource_env = resource_env,
        companion_executables = companion_executables,
        resources = resources,
        haskell_worker = haskell_worker,
        run_env = run_env,
        test_rule_timeout_ms = test_rule_timeout_ms,
        visibility = kwargs.get("visibility", []),
    )
