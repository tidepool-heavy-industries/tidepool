# tidepool — generic facade and utilities

This package re-exports Tidepool compiler, heap, effect, runtime and declaration
APIs. It owns the build-bound Haskell stdlib, the toolchain stamp utility and
`tidepool-compile-report`. Source-bundle mechanics belong to
`tidepool-toolchain::source_bundle`.

The Exomonad crates own runtime composition and tooling. See `exomonad/host`
for actor launch, `exomonad/assets` for embedded sources and scaffold data,
and `exomonad/run-map` for inspection of retained runs.
Do not add host re-exports or dependencies here. The generic library and utility
builds must remain independently usable without those inputs.
