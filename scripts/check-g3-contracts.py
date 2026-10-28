#!/usr/bin/env python3
"""Bounded G3 migration searches, not a Haskell/Rust parser or semantic proof.

Only the reviewed paths and legacy spellings below are checked. Compilers and
the compiler/lifecycle matrices own authority, whole-query and cleanup semantics.
Comments and literals are masked while retaining source offsets for diagnostics.
"""
import argparse
from dataclasses import dataclass
import json
from pathlib import Path
import re
import sys


@dataclass(frozen=True)
class Rule:
    id: str
    tasks: str
    purpose: str
    paths: tuple[str, ...]
    patterns: tuple[str, ...]
    allowed_paths: tuple[str, ...] = ()


HASKELL = ("bridge/haskell/src/Tidepool/**/*.hs",
           "bridge/haskell/execution-schema/Tidepool/**/*.hs")
RUNTIME = ("tidepool/runtime/src/session/**/*.rs", "exomonad/actor/src/**/*.rs")
INTERNAL_MODULE = "bridge/haskell/src/Tidepool/StageNativeInventory/Internal.hs"
# The accepted constructor fence names these four upper issuers exactly.
INTERNAL_ISSUERS = tuple("bridge/haskell/src/Tidepool/" + name + ".hs" for name in (
    "StageNativeInventory", "GhcPipeline", "CompilerProducts", "CertifiedProducts"))
RULES = (
    Rule("G3-C01", "1.1,1.2", "delete legacy standing/projection APIs and witness definitions", HASKELL, (
        r"\b(?:CurrentOriginalInventory|currentOriginalBindingsExcept|keepPreparedTop|skippedFromRecovery|pprOriginalReferences|ownedPprOriginalReferences|pprOriginalBindings|ownedPprOriginalBindings|actualOriginalNamesRef|actualOriginalReferencesRef|completionExternalOriginals|completionExternalOriginalBindings|targetOriginalReferences)\b",
        # Task 1.2's exact deletion manifest and the reviewed cpiProducts legacy
        # spelling include wrappers even when absent from the baseline.
        r"\b(?:currentOriginalAvailability|currentOriginalProducts|currentOriginalPackages|currentOriginalFinalized|currentReconciledOriginalProducts|currentOriginalMetadata|currentOriginalNames|currentOriginalExternalNames|OriginalBindingSelection|obsBindings|obsHomeOwners|pmciExternalOriginals|pmciExternalBindings|cpiProducts)\b",
        r"\btype\s+(?:NativeGroupKey|PriorHomeGroup|PackageWitness)\s*=\s*\(",
        r"\btype\s+GlobalWitnessFor\s+reference\s*=\s*\(",
        r"\bCertifiedPackageEvidence\s+!Text\s+!Text\s+!Text\b",
        r"\bPackageOwner\s+T\.Text\s+T\.Text\s+T\.Text\b",
        r"\b(?:readWorldSourceInputs|WorldSourceClosureEntry)\b",
    )),
    Rule("G3-C02", "1.1", "keep native inventory below projection and recovery", (
        "bridge/haskell/src/Tidepool/StageNativeInventory.hs",
        INTERNAL_MODULE,
    ), (r"\bimport\s+(?:qualified\s+)?Tidepool\.(?:OriginalProductRoots|ExecutionProjection|PreparedRecovery|GhcPipeline|CertifiedProducts|CompilerProducts)\b",)),
    Rule("G3-C02", "1.1", "limit inventory constructors to the four reviewed issuers", (
        "bridge/haskell/**/*.hs",
    ), (r"\bimport\s+(?:qualified\s+)?Tidepool\.StageNativeInventory\.Internal\b",),
         allowed_paths=INTERNAL_ISSUERS),
    Rule("G3-C02", "1.1", "keep execution schema below exact scope", (
        "bridge/haskell/execution-schema/Tidepool/ExecutionSchema.hs",
    ), (r"\bimport\s+(?:qualified\s+)?Tidepool\.ExactScope\b",)),
    Rule("G3-C03", "1.4", "delete partial prior-product lookup routes", (
        "tidepool/toolchain/src/certified_products.rs",
        "tidepool/toolchain/src/declaration_context.rs",
    ), (
        r"\b(?:prior_nominal_member|prior_nominal_product)\b",
        r"\b(?:prior_program_product|receipt_source_member)\s*\(",
        r"\bOption\s*<\s*(?:&\s*(?:'[A-Za-z_][A-Za-z_0-9]*\s+)?(?:mut\s+)?)?(?:(?:::)?[A-Za-z_][A-Za-z_0-9]*\s*::\s*)*PriorNativeProductReference\b",
    )),
    # The transport row accessor has the same method name and owner argument,
    # but returns borrowed Option<&Arc<_>>. Only this removed owned-result API
    # in certified_products.rs is prohibited; this is not an impl-body parser.
    Rule("G3-C03", "1.4", "delete the owned target_original selector", (
        "tidepool/toolchain/src/certified_products.rs",
    ), (r"\bfn\s+target_original\s*\(\s*&self\s*,\s*owner\s*:\s*&\s*(?:[A-Za-z_][A-Za-z_0-9]*\s*::\s*)*CachedHomeOwner\s*,?\s*\)\s*->\s*CertResult\s*<\s*Option\s*<\s*Arc\s*<\s*(?:[A-Za-z_][A-Za-z_0-9]*\s*::\s*)*ArtifactEntry\s*>\s*>\s*>",)),
    Rule("G3-C04", "2.1,2.2,2.3", "delete alternate return and cell lifecycle authority", RUNTIME, (
        r"\b(?:resume_superseded_classified|resume_superseded_value|accept_retired_return|restore_lexical_scope|publication_empty)\b",
        r"\bOwnerStamp\s*::\s*capture\b",
        r"\bowned\s*\.\s*private\b",
        r"\bworkbench\s*:\s*Option\s*<\s*(?:[A-Za-z_][A-Za-z_0-9]*\s*::\s*)*ResidentWorkbench\b",
        # Deliberately bounded to the reviewed flat struct's fields. The guard
        # remains legal on non-cell custody helpers and in their implementations.
        r"\bstruct\s+OwnedExecution\b[^;{]*\{[^{}]*?\bParkedHoleAbortGuard\b",
    )),
)

# Exact owner files must exist even if other files still satisfy a glob.
REQUIRED = (
    "bridge/haskell/src/Tidepool/StageNativeInventory.hs",
    "bridge/haskell/execution-schema/Tidepool/ExecutionSchema.hs",
    "tidepool/toolchain/src/certified_products.rs",
    "tidepool/toolchain/src/declaration_context.rs",
    "tidepool/runtime/src/session/admission.rs",
    "tidepool/runtime/src/session/resident.rs",
    "tidepool/runtime/src/session/source_admission.rs",
    INTERNAL_MODULE,
    "exomonad/actor/src/resident_actor/owned_workbench.rs",
)

LIMITATIONS = (
    "Reviewed legacy spellings and owning paths only; renamed routes require review.",
    "OwnedExecution guard search covers flat struct fields, not nested brace syntax.",
    "Whole-query construction, issuer authority and lifecycle semantics require compiler and runtime tests.",
)


class MissingInputs(ValueError):
    def __init__(self, errors, report):
        super().__init__("; ".join(errors))
        self.report = report


def mask_noncode(source, haskell):
    """Lexical masking only; no attempt to recognize declarations or expressions."""
    line_comment, block_open, block_close = ("--", "{-", "-}") if haskell else ("//", "/*", "*/")
    # A character literal has a closing quote; Rust lifetimes and Haskell's
    # identifier apostrophes do not. Rust raw strings can contain comment marks.
    token = re.compile(r'"|\'(?:\\.|[^\'\\\n])\'|' + re.escape(line_comment)
                       + "|" + re.escape(block_open)
                       + ("" if haskell else r'|\b(?:br|r)(\#*)"'))
    output = list(source)
    position = 0
    while match := token.search(source, position):
        start, end = match.span()
        spelling = match.group()
        if spelling == line_comment:
            end = source.find("\n", end)
            if end < 0:
                end = len(source)
        elif spelling == block_open:
            depth = 1
            delimiter = re.compile(re.escape(block_open) + "|" + re.escape(block_close))
            while depth and (boundary := delimiter.search(source, end)):
                depth += 1 if boundary.group() == block_open else -1
                end = boundary.end()
            if depth:
                end = len(source)
        elif spelling == '"':
            closing = re.compile(r'\\.|"', re.DOTALL)
            while boundary := closing.search(source, end):
                end = boundary.end()
                if boundary.group() == '"':
                    break
            else:
                end = len(source)
        elif spelling.startswith(("r", "br")):
            closing = '"' + match.group(1)
            found = source.find(closing, end)
            end = len(source) if found < 0 else found + len(closing)
        output[start:end] = ["\n" if c == "\n" else " " for c in source[start:end]]
        position = end
    return "".join(output)


def check(root):
    """Return diagnostics and the exact checked path set; missing inputs refuse."""
    errors = []
    for relative in REQUIRED:
        if not (root / relative).is_file():
            errors.append(f"missing required input: {relative}")
    selected = {}
    for rule in RULES:
        for selector in rule.paths:
            paths = sorted(path for path in root.glob(selector) if path.is_file())
            if not paths:
                errors.append(f"{rule.id}: no required inputs for {selector}")
            for path in paths:
                selected.setdefault(path.relative_to(root).as_posix(), []).append(rule)
    diagnostics = []
    for relative, rules in sorted(selected.items()):
        source = (root / relative).read_text(encoding="utf-8")
        code = mask_noncode(source, relative.endswith(".hs"))
        for rule in rules:
            if relative in rule.allowed_paths:
                continue
            for pattern in rule.patterns:
                for match in re.finditer(pattern, code):
                    # For the bounded struct pattern, report the forbidden field.
                    offset = match.end() - len("ParkedHoleAbortGuard") if "struct\\s+OwnedExecution" in pattern else match.start()
                    diagnostics.append({"file": relative, "line": source.count("\n", 0, offset) + 1,
                                        "rule": rule.id, "tasks": rule.tasks,
                                        "purpose": rule.purpose,
                                        "match": " ".join(source[match.start():match.end()].split())})
    if errors:
        raise MissingInputs(errors, make_report(diagnostics, sorted(selected), errors))
    return diagnostics, sorted(selected)


def make_report(diagnostics, checked, errors=()):
    return {"schema": 1, "checked_inputs": checked, "input_errors": list(errors),
            "violations": diagnostics, "limitations": LIMITATIONS}


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, required=True, help="declared source snapshot root")
    parser.add_argument("--output", type=Path, help="write the check report as JSON")
    options = parser.parse_args(argv)
    status = 0
    try:
        diagnostics, checked = check(options.root)
        report = make_report(diagnostics, checked)
    except MissingInputs as error:
        report = error.report
        diagnostics, checked = report["violations"], report["checked_inputs"]
        print(f"G3 inputs: {error}", file=sys.stderr)
        status = 2
    except (OSError, ValueError) as error:
        print(f"G3 inputs: {error}", file=sys.stderr)
        return 2
    if options.output:
        try:
            options.output.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
        except OSError as error:
            print(f"G3 report: {error}", file=sys.stderr)
            return 2
    for diagnostic in diagnostics:
        print(f"{diagnostic['file']}:{diagnostic['line']}: {diagnostic['rule']} "
              f"(Task {diagnostic['tasks']}): {diagnostic['purpose']}: {diagnostic['match']}", file=sys.stderr)
    print(f"G3 contracts: {len(checked)} files, {len(diagnostics)} violations", file=sys.stderr)
    return status or (1 if diagnostics else 0)


if __name__ == "__main__":
    sys.exit(main())
