"""One local source-backed runtime action and its ordinary CLI entrypoint."""


def _local_runtime_impl(ctx):
    # Compiler source authority binds this output's absolute paths during issuance.
    output = ctx.actions.declare_output("local-runtime", dir = True, has_content_based_path = False)
    command = cmd_args(ctx.attrs.qualification[RunInfo], "assemble-local-runtime", "--output", output.as_output())
    for name in ["host", "view_helper", "frontend", "worker", "sources", "assets", "workspace_gitlink", "workspace_git_bundle", "entrypoint_template"]:
        command.add("--" + name.replace("_", "-"), getattr(ctx.attrs, name))
    command.add("--runtime-tools", ctx.attrs.runtime_tools_root, "--ghc-libdir", ctx.attrs.ghc_libdir_root)
    command.add(cmd_args(hidden = [ctx.attrs.runtime_tools, ctx.attrs.ghc_libdir]))
    command.add("--profile", ctx.attrs.profile)
    ctx.actions.run(command, category = "local_runtime", local_only = True, allow_cache_upload = False)
    return [DefaultInfo(default_output = output), RunInfo(args = cmd_args(output.project("bin/exomonad")))]


local_runtime = rule(
    impl = _local_runtime_impl,
    attrs = {
        "host": attrs.source(),
        "view_helper": attrs.source(),
        "frontend": attrs.source(),
        "worker": attrs.source(),
        "sources": attrs.source(),
        "assets": attrs.source(),
        "workspace_gitlink": attrs.source(),
        "workspace_git_bundle": attrs.source(),
        "runtime_tools": attrs.source(),
        "runtime_tools_root": attrs.string(),
        "ghc_libdir": attrs.source(),
        "ghc_libdir_root": attrs.string(),
        "entrypoint_template": attrs.source(default = "//build/package:native_entrypoint"),
        "qualification": attrs.exec_dep(default = "//build/package:qualification_script", providers = [RunInfo]),
        "profile": attrs.enum(["fast-dev", "debug", "production"]),
    },
)
