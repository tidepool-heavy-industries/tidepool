def _tidepool_facade_build_inputs_impl(ctx):
    inputs = ctx.actions.symlinked_dir(
        "tidepool_facade_build_source_root",
        {
            "Cargo.toml": ctx.attrs.cargo_manifest,
            "bridge/haskell": ctx.attrs.haskell_sources[DefaultInfo].default_outputs[0],
        },
        has_content_based_path = True,
    )
    return [DefaultInfo(default_output = inputs)]

tidepool_facade_build_inputs = rule(
    impl = _tidepool_facade_build_inputs_impl,
    attrs = {
        "cargo_manifest": attrs.source(),
        "haskell_sources": attrs.dep(),
    },
)

def _exomonad_assets_build_inputs_impl(ctx):
    inputs = ctx.actions.symlinked_dir(
        "exomonad_assets_build_source_root",
        {
            "Cargo.toml": ctx.attrs.cargo_manifest,
            "build/native-workspace-gitlink.json": ctx.attrs.workspace_gitlink,
            "build/harness-browser-source-identity.json": ctx.attrs.browser_source_identity,
            "bridge/haskell": ctx.attrs.haskell_sources[DefaultInfo].default_outputs[0],
            "exomonad/prompts": ctx.attrs.guide_sources[DefaultInfo].default_outputs[0],
            "exomonad/examples/workspace": ctx.attrs.workspace_sources[DefaultInfo].default_outputs[0],
        },
        has_content_based_path = True,
    )
    return [DefaultInfo(default_output = inputs)]

exomonad_assets_build_inputs = rule(
    impl = _exomonad_assets_build_inputs_impl,
    attrs = {
        "cargo_manifest": attrs.source(),
        "workspace_gitlink": attrs.source(),
        "browser_source_identity": attrs.source(default = "root//web:browser_runtime_source_identity"),
        "haskell_sources": attrs.dep(),
        "guide_sources": attrs.dep(default = "//exomonad/prompts:scaffold_guides"),
        "workspace_sources": attrs.dep(),
    },
)
