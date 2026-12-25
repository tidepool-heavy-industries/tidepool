"""Shared native compiler profiles selected through Buck config."""

GENERATED_RUST_POLICY_ENV = "TIDEPOOL_NATIVE_RUST_POLICY"

_PROFILES = ["fast-dev", "debug", "production"]
_HOT_RUST_PACKAGES = ["tidepool-codegen", "tidepool-repr", "tidepool-heap", "tidepool-toolchain"]

# Incremental actions retain mutable local compiler state. Limit that cost to
# the resident development loop, including the matching libtest harnesses.
_INCREMENTAL_RUST_PACKAGES = [
    "exomonad-actor",
    "exomonad-host",
    "exomonad-run-map",
    "exomonad-run-state",
    "exomonad-workspace",
    "tidepool-runtime",
]

def selected_native_profile():
    profile = read_root_config("tidepool", "profile", "fast-dev")
    if profile not in _PROFILES:
        fail("unknown Tidepool native profile %r; expected one of %s" % (profile, ", ".join(_PROFILES)))
    return profile

def rust_optimization_level(package_name, is_library):
    # Fast-dev reuses optimized hot libraries. Test harnesses, including
    # engine unit tests that compile their owning code again, stay at O0.
    profile = selected_native_profile()
    if profile == "production":
        return "3"
    if profile == "debug":
        return "0"
    return "3" if is_library and package_name in _HOT_RUST_PACKAGES else "0"

def haskell_optimization_flags():
    return ["-O2"] if selected_native_profile() == "production" else []

def rust_incremental_enabled(package_name, target_name, is_library = False, is_test = False):
    if selected_native_profile() != "fast-dev" or package_name not in _INCREMENTAL_RUST_PACKAGES:
        return False
    if is_library:
        return True
    # Both shared and isolated harnesses pass the generated unit target name
    # before any private executable suffix is added.
    if is_test:
        return target_name == package_name.replace("-", "_") + "_unit_tests" or (
            package_name == "exomonad-host" and target_name == "exomonad_unit_tests"
        )
    return package_name == "exomonad-host" and target_name == "exomonad"

def rust_optimization_flags(level, flags):
    for flag in flags:
        if flag == "-O" or flag.startswith("-Copt-level") or flag.startswith("opt-level") or flag.startswith("--codegen=opt-level"):
            fail("optimization belongs to native profile policy, not rustc_flags")
    return ["-Copt-level=" + level] + list(flags)

def generated_rust_optimization_level(policy):
    profile = selected_native_profile()
    if policy == "harness":
        return "2" if profile == "production" else "0"
    if policy == "dependency":
        return "0" if profile == "debug" else "2"
    fail("unknown generated Rust policy %r" % policy)


def generated_rust_policy_environment(env):
    env = dict(env)
    policy = env.pop(GENERATED_RUST_POLICY_ENV, "dependency")
    return (env, generated_rust_optimization_level(policy))
