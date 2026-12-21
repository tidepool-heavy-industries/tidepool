#!/usr/bin/env python3
"""Project pinned Cabal component metadata into native production/test targets."""
import argparse
from dataclasses import dataclass, replace
from enum import Enum
import hashlib
import importlib.util
import os
import json
from pathlib import Path
import re
import subprocess

ROOT = Path(__file__).resolve().parents[1]
PACKAGE = ROOT / "bridge/haskell"
WORKSPACE = ROOT / ".exomonad/workspace"
EFFECTS = {"Tidepool.Effects", "Tidepool.Effects.Core", "Tidepool.Effects.Authored"}
PROTOCOL_MODULES = {
    "Tidepool.Effects.Row",
    "Tidepool.Internal.ActorProfiles",
    "Tidepool.Internal.ModelControl",
    "Tidepool.Inspection.Display",
}
PROTOCOL_TEST_MODULES = {"TupleDisplayFixtures": "test-display-tree/TupleDisplayFixtures.hs"}


class ComponentKind(Enum):
    LIBRARY = "library"
    EXECUTABLE = "executable"
    TEST_SUITE = "test-suite"


class Phase(Enum):
    PRODUCTION = "production"
    TESTS = "tests"
    BENCHMARKS = "benchmarks"


class RuntimeInputRole(Enum):
    FILE = "file"
    EXECUTABLE = "executable"
    DIRECTORY = "directory"
    SEARCH_LIST = "search-list"
    LIBRARY_SEARCH_LIST = "library-search-list"


@dataclass(frozen=True)
class RuntimeInput:
    expression: str
    role: RuntimeInputRole


@dataclass(frozen=True)
class Dependency:
    package: str
    libraries: tuple[str | None, ...]
    version_range: str


@dataclass(frozen=True)
class BuildTool:
    package: str
    component: str
    version_range: str


@dataclass(frozen=True)
class Component:
    kind: ComponentKind
    phase: Phase
    name: str
    main: str | None
    source_dirs: tuple[str, ...]
    modules: tuple[str, ...]
    language: str
    extensions: tuple[str, ...]
    ghc_options: tuple[str, ...]
    dependencies: tuple[Dependency, ...]
    tools: tuple[BuildTool, ...]


def normalized_components(metadata):
    if metadata["schema"] != 1:
        raise ValueError("unsupported Cabal metadata schema")
    if not metadata["compiler"].startswith("ghc-") or metadata["platform"] != "x86_64-linux":
        raise ValueError("Cabal metadata needs a supported pinned GHC/native platform mapping")
    source = (PACKAGE / "tidepool-extract.cabal").read_bytes()
    if metadata["source_sha256"] != hashlib.sha256(source).hexdigest():
        raise ValueError("Cabal metadata does not describe the current package source")
    package_name = metadata["package"]
    roster = {}
    configurations = metadata["configurations"]
    if [configuration["phase"] for configuration in configurations] != [phase.value for phase in Phase]:
        raise ValueError("Cabal metadata needs explicit production/tests/benchmarks configurations")
    for configuration in configurations:
        phase = Phase(configuration["phase"])
        flags = configuration["flags"]
        for flag, enabled in (("test-tools", phase != Phase.PRODUCTION),
                              ("benchmarks", phase == Phase.BENCHMARKS)):
            if flag in flags and flags[flag] is not enabled:
                raise ValueError(f"Cabal {phase.value} configuration has unexpected {flag} assignment")
        names = set()
        for value in configuration["components"]:
            component = Component(
                ComponentKind(value["kind"]), phase, value["name"], value["main"],
                tuple(value["source_dirs"]), tuple(value["modules"]), value["language"],
                tuple(value["extensions"]), tuple(value["ghc_options"]),
                tuple(Dependency(dependency["package"], tuple(dependency["libraries"]),
                                 dependency["version_range"]) for dependency in value["dependencies"]),
                tuple(BuildTool(tool["package"], tool["component"], tool["version_range"])
                      for tool in value["tools"]))
            if value["phase"] != phase.value or component.name in names:
                raise ValueError(f"duplicate/mismatched Cabal component in {phase.value}: {component.name}")
            names.add(component.name)
            if component.name in roster:
                previous = roster[component.name]
                if replace(component, phase=previous.phase) != previous:
                    raise ValueError(f"Cabal flags create unsupported native component variants: {component.name}")
            else:
                roster[component.name] = component
    labels = [component.name.replace("-", "_") for component in roster.values()]
    if len(labels) != len(set(labels)):
        raise ValueError("Cabal component names collide at the native label boundary")
    return package_name, roster


def read_metadata(path=None):
    if path is not None:
        return json.loads(Path(path).read_text())
    # The standalone native bootstrap does not depend on this generated output.
    command = ["bash", str(ROOT / "scripts/buck2-run.sh"), "run", "--local-only", "-c", "remote.enabled=false",
               "//build/haskell/cabal-metadata:metadata", "--",
               str(PACKAGE / "tidepool-extract.cabal")]
    completed = subprocess.run(command, check=True, text=True, stdout=subprocess.PIPE)
    return json.loads(completed.stdout)


def literal(value):
    return json.dumps(value, indent=4)


def normalized_path(path):
    return re.sub(r"[/.-]", "_", path)


def workspace_source_paths():
    owner = ROOT / "scripts/workspace-git-resource.py"
    spec = importlib.util.spec_from_file_location("workspace_git_resource", owner)
    resource = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(resource)
    return resource.selected_source_paths(ROOT, "git")


def absolute_path(path):
    return Path(os.path.abspath(path))


def workspace_path(path):
    return absolute_path(path).is_relative_to(WORKSPACE)


def declared_source(path, workspace_sources=None):
    path = absolute_path(path)
    if workspace_path(path):
        selected = workspace_source_paths() if workspace_sources is None else workspace_sources
        return path.relative_to(WORKSPACE).as_posix() in selected
    return path.is_file()


def resource_paths(root, workspace_sources):
    root = absolute_path(root)
    if workspace_path(root):
        return [WORKSPACE / relative for relative in workspace_sources
                if (WORKSPACE / relative).is_relative_to(root)]
    return [path for path in sorted(root.rglob("*"))
            if path.is_file() and path.suffix in {".hs", ".hs-boot", ".json", ".cbor", ".txt"}]


def source_location(path):
    path = absolute_path(path)
    if path.is_relative_to(PACKAGE.resolve()):
        return path.relative_to(PACKAGE.resolve()).as_posix()
    if path.is_relative_to(WORKSPACE):
        relative = path.relative_to(WORKSPACE).as_posix()
        return "toolchains//:workspace_git_resource[source_" + normalized_path(relative) + "]"
    persona = ROOT / "exomonad/examples/persona/.exomonad"
    if path.is_relative_to(persona):
        return "//exomonad/examples/persona:authored_haskell_" + normalized_path(path.relative_to(persona).as_posix())
    raise ValueError(f"source {path} needs an owning native source export")


def is_jev_core(module):
    return module == "Jev.Core" or module.startswith("Jev.Core.")


def protocol_source_label(relative):
    path = "bridge/haskell/" + relative
    return "//bridge/protocol:generated[" + path.replace("/", "_").replace(".", "_") + "]"


def source(module, roots, workspace_sources=None):
    path = module.replace(".", "/") + ".hs"
    if module in EFFECTS:
        return path, "//bridge/mcp:effects_generated[" + path.replace("/", "_").replace(".", "_") + "]"
    if module in PROTOCOL_MODULES:
        return path, protocol_source_label("lib/" + path)
    if module in PROTOCOL_TEST_MODULES:
        return path, protocol_source_label(PROTOCOL_TEST_MODULES[module])
    if module == "Project.Checks" and "generated/pinned" in roots:
        return path, "//exomonad/host:workspace_pinned_check_source"
    if is_jev_core(module) and "generated/jev/core" in roots:
        return path, "toolchains//:jev_sources[" + normalized_path("core/" + path) + "]"
    candidates = [PACKAGE / root / path for root in roots if not root.startswith("generated/")]
    found = [source_location(candidate) for candidate in candidates if declared_source(candidate, workspace_sources)]
    if len(found) != 1:
        raise ValueError(f"module {module} needs one declared source under {roots}: {found}")
    return path, found[0]


def dependencies_for(component, roster, package_name):
    packages = set()
    libraries = set()
    for dependency in component.dependencies:
        if dependency.package == package_name:
            for library in dependency.libraries:
                name = library or package_name
                if name not in roster or roster[name].kind != ComponentKind.LIBRARY:
                    raise ValueError(f"missing native Cabal library {name} required by {component.name}")
                libraries.add(name)
        elif dependency.libraries != (None,):
            raise ValueError(f"external Cabal sublibrary needs a native package mapping: {dependency}")
        elif dependency.package != "base":
            packages.add(dependency.package)
    return sorted(packages), sorted(libraries)


def installed_link_packages(component, roster, package_name, ancestors=()):
    name = component.name
    if name in ancestors:
        raise ValueError("cyclic native library dependency: " + " -> ".join((*ancestors, name)))
    packages, libraries = dependencies_for(component, roster, package_name)
    closure = set(packages)
    for library in libraries:
        closure.update(installed_link_packages(roster[library], roster, package_name, (*ancestors, name)))
    return sorted(closure)


def native_library_link_order(libraries, roster, package_name):
    """Static archives must precede their dependency archives."""
    visited = set()
    ordered = []

    def visit(name, ancestors):
        if name in ancestors:
            raise ValueError("cyclic native library dependency: " + " -> ".join((*ancestors, name)))
        if name in visited:
            return
        _, dependencies = dependencies_for(roster[name], roster, package_name)
        for dependency in reversed(dependencies):
            visit(dependency, (*ancestors, name))
        visited.add(name)
        ordered.append(name)

    for library in reversed(libraries):
        visit(library, ())
    direct = set(libraries)
    return [name for name in reversed(ordered) if name in direct]


def fields_for(component, roster, package_name, workspace_sources=None):
    roots = component.source_dirs
    srcs = {}
    if component.kind != ComponentKind.LIBRARY:
        if not component.main or Path(component.main).suffix != ".hs":
            raise ValueError(f"{component.name} needs an implemented native Haskell main source")
        candidates = [PACKAGE / root / component.main for root in roots if not root.startswith("generated/")]
        found = [source_location(candidate) for candidate in candidates if declared_source(candidate, workspace_sources)]
        if len(found) != 1:
            raise ValueError(f"component {component.name} needs one declared main-is: {found}")
        srcs["Main.hs"] = found[0]
    elif component.main is not None:
        raise ValueError(f"library {component.name} cannot have an executable main")
    for module in component.modules:
        path, target = source(module, roots, workspace_sources)
        if path in srcs:
            raise ValueError(f"duplicate native source module in {component.name}: {module}")
        srcs[path] = target
    packages, libraries = dependencies_for(component, roster, package_name)
    dependencies = [":" + library.replace("-", "_")
                    for library in native_library_link_order(libraries, roster, package_name)]
    flags = ["-X" + component.language]
    flags += ["-X" + extension for extension in component.extensions]
    flags += list(component.ghc_options)
    return roots, srcs, packages, dependencies, flags


def render(metadata=None):
    package_name, roster = normalized_components(read_metadata() if metadata is None else metadata)
    jev_sources = sorted({
        "core/" + module.replace(".", "/") + ".hs"
        for component in roster.values()
        if "generated/jev/core" in component.source_dirs
        for module in component.modules
        if is_jev_core(module)
    })
    workspace_sources = (workspace_source_paths() if any(
        workspace_path(PACKAGE / root)
        for component in roster.values() for root in component.source_dirs
        if not root.startswith("generated/")
    ) else ())
    lines = ['# @generated by scripts/buck2-haskell-components.py from pinned Cabal component metadata.',
             'load("@prelude//:rules.bzl", "filegroup", "haskell_binary", "haskell_library", "sh_test")',
             'load("//build/haskell:defs.bzl", "haskell_component_flags", "haskell_component_link_flags")', '',
             "JEV_SOURCE_PATHS = " + literal(jev_sources), '',
             "WORKSPACE_SOURCE_PATHS = " + literal(["source/" + path for path in workspace_sources]), '']
    lines += ['def declare_haskell_components():']
    for component in roster.values():
        if component.tools and component.kind != ComponentKind.TEST_SUITE:
            raise ValueError(f"{component.name} needs a native build-tool implementation")
        roots, srcs, packages, dependencies, flags = fields_for(component, roster, package_name, workspace_sources)
        link_packages = installed_link_packages(component, roster, package_name)
        name = component.name.replace("-", "_")
        suite = component.kind == ComponentKind.TEST_SUITE
        binary = name + "_bin" if suite else name
        production = component.phase == Phase.PRODUCTION or name == "execution_corpus_producer"
        library = component.kind == ComponentKind.LIBRARY
        toolchain = ("haskell_with_extractor_source_inputs" if name == "tidepool_extract_internal"
                     else "haskell" if production else "haskell_tests")
        rule = ["haskell_library(" if library else "haskell_binary(", f"    name = {literal(binary)},",
                f"    srcs = {literal(srcs)},", f"    deps = {literal(dependencies)},"]
        if not library:
            rule += ['    link_style = "static_pic",']
        rule += [f'    _haskell_toolchain = "toolchains//:{toolchain}",',
                 f"    compiler_flags = haskell_component_flags({literal(packages)}, {literal(flags)}),",
                 f"    linker_flags = haskell_component_link_flags({literal(link_packages)}, {literal(list(component.ghc_options))}, dynamic = {not library}),",
                 '    visibility = ["PUBLIC"],', ")", ""]
        lines.extend("    " + line if line else "" for line in "\n".join(rule).splitlines())
        if name in {"tidepool_extract_internal", "tidepool_extract_bin"}:
            profile_rule = list(rule)
            profile_rule[1] = f"    name = {literal(binary + '_profile')},"
            profile_flags = flags + ["-g3", "-fexpose-internal-symbols", "-finfo-table-map"]
            for index, line in enumerate(profile_rule):
                if line.startswith("    compiler_flags = "):
                    profile_rule[index] = f"    compiler_flags = haskell_component_flags({literal(packages)}, {literal(profile_flags)}),"
                elif line.startswith("    deps = "):
                    profile_rule[index] = f"    deps = {literal([dep + '_profile' if dep == ':tidepool_extract_internal' else dep for dep in dependencies])},"
            lines.extend("    " + line if line else "" for line in "\n".join(profile_rule).splitlines())
        if not suite:
            continue
        # Runtime sources preserve the owning package's paths; mutable fixture
        # writes take place only in the existing runner's private copy.
        resources = {}
        for root in sorted(set(roots) | {"lib", "actors"}):
            if root.startswith("generated/"):
                continue
            for path in resource_paths(PACKAGE / root, workspace_sources):
                resolved = absolute_path(path)
                relative = ("workspace/.exomonad/" + resolved.relative_to(WORKSPACE).as_posix()
                            if resolved.is_relative_to(WORKSPACE)
                            else "persona/.exomonad/" + resolved.relative_to(ROOT / "exomonad/examples/persona/.exomonad").as_posix()
                            if resolved.is_relative_to(ROOT / "exomonad/examples/persona/.exomonad")
                            else resolved.relative_to(PACKAGE.resolve()).as_posix())
                if "Prelude_cbor" not in path.parts:
                    resources[relative] = source_location(path)
        for module in sorted(PROTOCOL_MODULES):
            path, producer = source(module, ["generated/protocol"])
            resources["lib/" + path] = producer
        for module in component.modules:
            if module in PROTOCOL_TEST_MODULES:
                relative = PROTOCOL_TEST_MODULES[module]
                resources[relative] = protocol_source_label(relative)
        rule = ["filegroup(", f"    name = {literal(name + '_resources')},", f"    srcs = {literal(resources)},", ")", ""]
        lines.extend("    " + line if line else "" for line in "\n".join(rule).splitlines())
        # One declaration owns each path's Buck expression and runtime role.
        # The runner roots these inputs before entering its mutable fixture copy.
        env = {
            "PATH": RuntimeInput('read_root_config("nix", "ghc_bin") + ":" + read_root_config("nix", "action_path")', RuntimeInputRole.SEARCH_LIST),
            "TIDEPOOL_GHC_LIBDIR": RuntimeInput('read_root_config("nix", "ghc_libdir")', RuntimeInputRole.DIRECTORY),
            "TIDEPOOL_TEST_EFFECTS_DIR": RuntimeInput(literal("$(location //bridge/mcp:effects_generated)"), RuntimeInputRole.DIRECTORY),
            "TIDEPOOL_PRELUDE_DIR": RuntimeInput(literal("$(location :facade_embedded_sources)/lib"), RuntimeInputRole.DIRECTORY),
            "TIDEPOOL_TEST_PYTHON": RuntimeInput(literal("$(exe toolchains//:python)"), RuntimeInputRole.EXECUTABLE),
        }
        runtime = [":" + binary, ":" + name + "_resources", "//bridge/mcp:effects_generated", ":facade_embedded_sources", "toolchains//:haskell_test_closure", "toolchains//:test_tools_closure"]
        children = {"declaration_join_test": ("DECLARATION_JOIN", "declaration_join_consumer"),
                    "source_boot_product_reuse_test": ("SOURCE_BOOT", "source_boot_child"),
                    "worker_response_test": ("WORKER_RESPONSE", "worker_response_child")}
        declared_tools = []
        for tool in component.tools:
            if tool.package != package_name or tool.component not in roster or roster[tool.component].kind != ComponentKind.EXECUTABLE:
                raise ValueError(f"{component.name} needs an implemented native build-tool edge: {tool}")
            declared_tools.append(tool.component.replace("-", "_"))
        if name in children:
            variable, child = children[name]
            if declared_tools != [child]:
                raise ValueError(f"{component.name} child-process contract differs from Cabal build-tool-depends")
            env["TIDEPOOL_TEST_" + variable + "_CHILD"] = RuntimeInput(literal("$(exe :" + child + ")"), RuntimeInputRole.EXECUTABLE)
            runtime.append(":" + child)
        elif declared_tools:
            raise ValueError(f"{component.name} needs a native runtime binding for its Cabal build tools")
        if name in {"cell_splitter_test", "module_candidates_codec"}:
            env["TIDEPOOL_CANDIDATE_FIXTURE_ISSUER"] = RuntimeInput(
                literal("$(exe //tidepool/toolchain:candidate_fixture_issuer)"),
                RuntimeInputRole.EXECUTABLE,
            )
            runtime.append("//tidepool/toolchain:candidate_fixture_issuer")
        if name in {"source_boot_product_reuse_test", "prepared_stg_pipeline_test"}:
            env.update({
                "TIDEPOOL_CANDIDATE_FIXTURE_ISSUER": RuntimeInput(literal("$(exe //tidepool/toolchain:candidate_fixture_issuer)"), RuntimeInputRole.EXECUTABLE),
                "TIDEPOOL_COMPILER_DEPLOYMENT": RuntimeInput(literal("$(location //build/package:compiler_deployment)"), RuntimeInputRole.FILE),
                "TIDEPOOL_EXTRACT": RuntimeInput(literal("$(exe //tidepool/extract-cmd:tidepool-extract)"), RuntimeInputRole.EXECUTABLE),
                "TIDEPOOL_EXTRACT_WORKER": RuntimeInput(literal("$(exe :tidepool_extract_bin)"), RuntimeInputRole.EXECUTABLE),
                "LD_LIBRARY_PATH": RuntimeInput(literal("$(location //build/package:tidepool_extract_runtime_libraries)"), RuntimeInputRole.LIBRARY_SEARCH_LIST),
            })
            runtime.extend(["//tidepool/toolchain:candidate_fixture_issuer", "//build/package:compiler_deployment", "//build/package:tidepool_extract_runtime_libraries"])
        if name == "source_boot_product_reuse_test":
            env.update({
                "TIDEPOOL_AUTHORED_FIXTURE_PARENT": RuntimeInput(literal("$(location //build/rust:fixture_packet_parent)"), RuntimeInputRole.FILE),
                "TIDEPOOL_AUTHORED_FIXTURE_CONTRACT": RuntimeInput(literal("$(location //tidepool/toolchain:tidepool_toolchain_unit_tests_binary_execution_contract)"), RuntimeInputRole.FILE),
                "TIDEPOOL_TEST_SYSTEMD_RUN": RuntimeInput(literal("$(location toolchains//:exomonad_runtime_tools)/bin/systemd-run"), RuntimeInputRole.EXECUTABLE),
                "TIDEPOOL_TEST_SYSTEMCTL": RuntimeInput(literal("$(location toolchains//:exomonad_runtime_tools)/bin/systemctl"), RuntimeInputRole.EXECUTABLE),
                "TIDEPOOL_TEST_NIX_STORE": RuntimeInput(literal("$(location toolchains//:exomonad_runtime_tools)/bin/nix-store"), RuntimeInputRole.EXECUTABLE),
                "TIDEPOOL_TEST_PACKAGE_PROFILE": RuntimeInput(literal("$(location //build/package:compiler_service_deployment)/compiler-package-profile-v2"), RuntimeInputRole.FILE),
                "TIDEPOOL_COMPILER_SERVICE_DEPLOYMENT": RuntimeInput(literal("$(location //build/package:compiler_service_deployment)/compiler-deployment.json"), RuntimeInputRole.FILE),
                "TIDEPOOL_COMPILER_SERVICE_SOURCE_CONFIG": RuntimeInput(literal("$(location //build/package:compiler_service_deployment)/compiler-service-source.bin"), RuntimeInputRole.FILE),
                "TIDEPOOL_TEST_REUSE_REPORT": RuntimeInput(literal("$(location //scripts:compiler_reuse_report)"), RuntimeInputRole.FILE),
                "TIDEPOOL_TEST_REUSE_REPORT_TESTS": RuntimeInput(literal("$(location //scripts:compiler_reuse_report_test_source)"), RuntimeInputRole.FILE),
            })
            runtime.extend(["//build/rust:fixture_packet_parent", "//tidepool/toolchain:tidepool_toolchain_unit_tests_binary_execution_contract", "toolchains//:exomonad_runtime_tools", "//build/package:compiler_service_deployment", "//scripts:compiler_reuse_report", "//scripts:compiler_reuse_report_test_source"])
        path_roles = " ".join(key + ":" + value.role.value for key, value in env.items())
        env_text = "{\n" + "\n".join("    " + literal(key) + ": " + value.expression + ","
                                    for key, value in env.items())
        env_text += "\n    " + literal("TIDEPOOL_TEST_INPUT_PATHS") + ": " + literal(path_roles) + ",\n}"
        rule = ["sh_test(", f"    name = {literal(name)},", '    test = "test-with-fixtures.sh",',
                f"    args = {literal(['$(exe :' + binary + ')', '$(location :' + name + '_resources)'])},",
                f"    resources = {literal(runtime)},", f"    env = {env_text},", "    labels = [\"haskell_component_suite\"],", "    test_rule_timeout_ms = 14400000,", '    visibility = ["PUBLIC"],', ")", ""]
        lines.extend("    " + line if line else "" for line in "\n".join(rule).splitlines())
    return "\n".join(lines) + "\n"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true")
    parser.add_argument("--metadata", type=Path, help="explicit producer output for source-only review")
    options = parser.parse_args()
    output = PACKAGE / "components.bzl"
    generated = render(read_metadata(options.metadata))
    if options.check:
        if not output.is_file() or output.read_text() != generated:
            raise SystemExit("stale native Haskell components; run scripts/buck2-haskell-components.py")
    else:
        output.write_text(generated)


if __name__ == "__main__":
    main()
