#!/usr/bin/env python3
"""Run a blocked five-workflow pilot, verify one admission, or summarize all slots."""
import argparse
import json
import os
import sys
from pathlib import Path

from agent_sharing.campaign import (SCENARIOS, build_receipt, check_workload, clean_source,
                                    drive, read, report, run_campaign, workload_call)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    build = commands.add_parser("build", help="build the production package and retain its exact source receipt")
    build.add_argument("--package", required=True, type=Path)
    run = commands.add_parser("run", help="run or resume the recorded 30-slot pilot")
    run.add_argument("--campaign", type=Path, required=True)
    run.add_argument("--package", type=Path, required=True, help="independent production build receipt")
    run.add_argument("--config", type=Path, required=True, help="private Persona provider template")
    run.add_argument("--seed", type=int, required=True, help="seed for block ordering")
    verify = commands.add_parser("verify")
    verify.add_argument("--admission", type=Path, required=True)
    verify.add_argument("--evidence", type=Path, required=True)
    summary = commands.add_parser("report")
    summary.add_argument("--campaign", type=Path, required=True)
    for command in (run, summary, verify):
        command.add_argument("--workload-checkout", type=Path,
                             help="original clean checkout that built the frozen package")
    worker = commands.add_parser("drive", help="execute the workload on one admitted host")
    worker.add_argument("scenario", choices=SCENARIOS)
    worker.add_argument("evidence", type=Path)
    args = parser.parse_args()
    if args.command == "build":
        build_receipt(args.package.resolve())
        return 0
    if args.command == "verify":
        from agent_sharing.evidence import verify_trial
        root, admission = args.evidence.resolve(), args.admission.resolve()
        if args.workload_checkout:
            checkout = args.workload_checkout.resolve(strict=True)
            selected = {**read(admission), "entrypoint": read(root / "trial.json")["exe"]}
            check_workload(checkout, selected)
            result = workload_call(checkout, selected["source"], "verify", root, config=admission)
        else:
            if clean_source() != read(admission)["source"]:
                raise ValueError("select the original workload checkout to verify this admission")
            result = verify_trial(root, admission)
        print(json.dumps(result, indent=2))
        return 0 if result["passed"] else 1
    if args.command == "drive":
        from agent_sharing.scenarios.stages import StageIncomplete
        try:
            drive(args.scenario, args.evidence.resolve())
        except StageIncomplete as error:
            print(str(error), file=sys.stderr)
            return 2
        except TimeoutError as error:
            print(str(error), file=sys.stderr)
            return 124
        return 0
    workload = args.workload_checkout.resolve(strict=True) if args.workload_checkout else None
    if args.command == "report" and workload is None and clean_source() != read(args.campaign / "campaign.json")["source"]:
        raise ValueError("select the original workload checkout to report this campaign")
    if args.command == "run":
        run_campaign(args.campaign.resolve(), args.package.resolve(), args.config.resolve(), args.seed,
                     workload_checkout=workload)
    summary = report(args.campaign.resolve(), workload_checkout=workload)
    print(json.dumps(summary, indent=2))
    if args.command == "run" and not all(row["passed"] for row in summary["slots"]):
        return 1
    return 0


if __name__ == "__main__":
    os.umask(0o077)
    raise SystemExit(main())
