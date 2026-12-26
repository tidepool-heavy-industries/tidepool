#!/usr/bin/env python3
"""Run an entire compiler-free, process-independent Rust test selection together."""
import argparse
import hashlib
import json
import math
import os
from pathlib import Path
import re
import subprocess
import sys
import time


class Once(argparse.Action):
    def __call__(self, parser, namespace, value, option_string=None):
        if getattr(namespace, self.dest) is not None:
            parser.error(f'{option_string} may only be supplied once')
        setattr(namespace, self.dest, value)


def parse_args(argv, *, require_binary=True):
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    if require_binary:
        parser.add_argument('binary', type=Path)
    parser.add_argument('--declared-exact', action='append', default=[])
    parser.add_argument('--exact', action='append', dest='exact_names', default=[])
    parser.add_argument('--list', action='store_true')
    parser.add_argument('--declared-timeout', type=float, action=Once)
    parser.add_argument('--declared-jobs', type=int, action=Once)
    parser.add_argument('--jobs', type=int, action=Once)
    parser.add_argument('--expected-count', type=int, action=Once)
    parser.add_argument('--timeout', type=float, action=Once)
    parser.add_argument('--output-dir', type=Path, action=Once)
    args = parser.parse_args(argv)
    if args.jobs is None:
        args.jobs = args.declared_jobs
    if args.timeout is None:
        args.timeout = args.declared_timeout
    if any(n is not None and n <= 0 for n in (args.jobs, args.expected_count, args.timeout)):
        parser.error('jobs, count and timeout must be positive')
    if args.timeout is not None and not math.isfinite(args.timeout):
        parser.error('timeout must be finite')
    if len(set(args.exact_names)) != len(args.exact_names):
        parser.error('--exact names must be unique')
    if args.exact_names and args.expected_count is None:
        args.expected_count = len(args.exact_names)
    return args


def discover(binary, *flags):
    result = subprocess.run([binary, '--list', '--format', 'terse', *flags],
                            timeout=30, capture_output=True, text=True)
    if result.returncode:
        raise ValueError(f'discovery exited {result.returncode}: {result.stderr[:2000]}')
    names = []
    for line in result.stdout.splitlines():
        if not line:
            continue
        if not line.endswith(': test') or not line[:-6] or line.startswith('-'):
            raise ValueError(f'unexpected libtest listing: {line!r}')
        names.append(line[:-6])
    if len(set(names)) != len(names):
        raise ValueError('duplicate libtest names')
    return names


def run(args):
    binary = str(args.binary.resolve(strict=True))
    names = discover(binary)
    ignored = discover(binary, '--ignored')
    if ignored:
        raise ValueError(f'ignored tests require isolated execution: {ignored[0]}')
    allowed = args.declared_exact or names
    if len(set(allowed)) != len(allowed) or set(allowed).difference(names):
        raise ValueError('stale or duplicate test alias')
    selected = args.exact_names or allowed
    missing = set(selected).difference(allowed)
    if missing:
        raise ValueError(f'unknown test: {sorted(missing)[0]}')
    if not selected or args.expected_count not in (None, len(selected)):
        raise ValueError(f'selected {len(selected)} tests, expected {args.expected_count or "at least one"}')
    if args.list:
        for name in selected:
            print(f'{name}: test')
        return

    jobs = min(len(selected), args.jobs or (1 if args.exact_names or args.declared_exact else min(8, os.cpu_count() or 1)))
    command = [binary, '--format', 'pretty', '--color', 'never', '--test-threads', str(jobs)]
    if args.exact_names or args.declared_exact:
        command.extend(['--exact', *selected])
    timeout = args.timeout or 300
    record = dict(selected=selected, selected_count=len(selected), command=command, timeout_seconds=timeout,
                  exit_code=None, executed_count=None, success=False)
    if args.output_dir:
        directory = args.output_dir
        directory.mkdir(mode=0o700, parents=True, exist_ok=True)
        if directory.is_symlink() or any(directory.iterdir()):
            raise ValueError(f'expected a fresh output directory: {directory}')
        with open(binary, 'rb') as source:
            record['binary_sha256'] = hashlib.file_digest(source, 'sha256').hexdigest()
        report = directory / 'pure-libtest.json'
        report.touch(mode=0o600, exist_ok=False)

    start = time.monotonic()
    try:
        result = subprocess.run(command, timeout=timeout, capture_output=True, text=True)
        record['exit_code'] = result.returncode
        text = result.stdout
        rows = re.findall(r'^test (.+?)(?: - should panic)? \.\.\. (.*)$', text, re.MULTILINE)
        if sorted(name for name, _ in rows) == sorted(selected):
            record['executed_count'] = sum(status in ('ok', 'FAILED') for _, status in rows)
        if result.returncode:
            raise ValueError(f'libtest exited {result.returncode}\n{text[-4000:]}{result.stderr[-2000:]}')
        summary = (f'test result: ok. {len(selected)} passed; 0 failed; 0 ignored; '
                   f'0 measured; {len(names) - len(selected)} filtered out;')
        if (record['executed_count'] != len(selected) or any(status != 'ok' for _, status in rows)
                or text.count('test result:') != 1 or not text.rstrip().splitlines()[-1].startswith(summary)):
            raise ValueError(f'inconsistent libtest results for {len(selected)} selected tests\n{text[-2000:]}')
        record['success'] = True
    except subprocess.TimeoutExpired:
        record['timeout'] = True
        raise
    finally:
        record['elapsed_seconds'] = time.monotonic() - start
        if args.output_dir:
            report.write_text(json.dumps(record) + '\n')
    label = ', '.join(selected) if len(selected) <= 3 else Path(binary).name
    print(f"{label}: {len(selected)} selected, {len(rows)} passed in {record['elapsed_seconds']:.2f}s")


def main(argv=None):
    args = parse_args(argv)
    try:
        if 'TIDEPOOL_REGEN_BRIDGED' in os.environ or 'TIDEPOOL_REGEN_PROTOCOL_GOLDENS' in os.environ:
            raise ValueError('libtest acceptance refuses fixture regeneration')
        run(args)
    except (OSError, ValueError, subprocess.TimeoutExpired) as error:
        print(f'Pure libtest: {error}', file=sys.stderr)
        return 1
    return 0


if __name__ == '__main__':
    sys.exit(main())
