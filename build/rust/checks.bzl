"""Declared rustc metadata, formatting and strict Clippy checks."""
load("@prelude//rust:build_params.bzl", "MetadataKind")
load("@prelude//rust:link_info.bzl", "DEFAULT_STATIC_LINK_STRATEGY", "RustLinkInfo")
load("@prelude//rust:outputs.bzl", "RustcExtraOutputsInfo")

def _checks_impl(ctx):
    proof = ctx.actions.declare_output("proof.json")
    command = cmd_args([ctx.attrs.python[RunInfo], ctx.attrs.driver,
                        "--rustfmt", ctx.attrs.rustfmt[RunInfo], "--output", proof.as_output()])
    for source in ctx.attrs.sources:
        outputs = source[DefaultInfo].default_outputs
        if len(outputs) != 1:
            fail("formatting source groups must expose one tree")
        command.add("--source-tree", outputs[0])
    for target in ctx.attrs.targets:
        command.add("--diagnostic", str(target.label), target[RustcExtraOutputsInfo].clippy.compile_output.diag_json)
    ctx.actions.run(command, category = "native_rust_checks", env = {"PATH": read_root_config("nix", "action_path")})
    return [DefaultInfo(default_output = proof)]

native_rust_checks = rule(
    impl = _checks_impl,
    attrs = {
        "sources": attrs.list(attrs.dep()),
        "targets": attrs.list(attrs.dep(providers = [RustcExtraOutputsInfo])),
        "driver": attrs.source(default = "//build/rust:native_checks_driver"),
        "python": attrs.exec_dep(default = "toolchains//:python", providers = [RunInfo]),
        "rustfmt": attrs.exec_dep(default = "toolchains//:rustfmt", providers = [RunInfo]),
    },
)

def _checked_rust_metadata_impl(ctx):
    proof = ctx.actions.declare_output("proof.json")
    ctx.actions.run(
        cmd_args(
            ctx.attrs.python[RunInfo],
            ctx.attrs.driver,
            "--metadata", ctx.attrs.rust_metadata,
            "--diagnostic", str(ctx.label), ctx.attrs.diagnostic,
            "--output", proof.as_output(),
        ),
        category = "rust_typecheck",
    )
    return [DefaultInfo(default_output = proof)]

_checked_rust_metadata = rule(
    impl = _checked_rust_metadata_impl,
    attrs = {
        "diagnostic": attrs.source(),
        "rust_metadata": attrs.source(),
        "driver": attrs.source(default = "//build/rust:native_checks_driver"),
        "python": attrs.exec_dep(default = "toolchains//:python", providers = [RunInfo]),
    },
)

def _library_check_impl(ctx):
    # Dependents already require the fallible metadata action. Requesting the
    # separate diagnostics action here would compile the same crate twice.
    info = ctx.attrs.library[RustLinkInfo].strategies[DEFAULT_STATIC_LINK_STRATEGY]
    return [DefaultInfo(default_output = info.outputs[MetadataKind("fast")])]

_library_check = rule(
    impl = _library_check_impl,
    attrs = {"library": attrs.dep(providers = [RustLinkInfo])},
)

def rust_checks(name, sources, visibility, library = False):
    target = ":" + name
    if sources:
        native_rust_checks(
            name = name + "_lint",
            sources = [sources],
            targets = [target],
            visibility = visibility,
        )
    if library:
        _library_check(name = name + "_check", library = target, visibility = visibility)
        return
    # The prelude can emit binary metadata alongside errors. Inspect both
    # outputs from the same configured rustc action before reporting success.
    _checked_rust_metadata(
        name = name + "_check",
        diagnostic = target + "[diag.json]",
        rust_metadata = target + "[check]",
        visibility = visibility,
    )
