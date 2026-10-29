"""Execute one Haskell-issued packet child under its canonical owned compiler."""
import argparse
import importlib.util
import os
from pathlib import Path
import sys

_SPEC = importlib.util.spec_from_file_location('packet_parent_runtime', Path(__file__).with_name('isolated-libtest.py'))
runner = importlib.util.module_from_spec(_SPEC)
_SPEC.loader.exec_module(runner)


def required_path(name):
    value = os.environ.get(name)
    if not value:
        raise ValueError('packet parent requires declared ' + name)
    path = Path(value)
    if not path.is_absolute():
        raise ValueError('packet parent requires absolute ' + name)
    return path


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('test_name')
    options = parser.parse_args(argv)
    packet = required_path('TIDEPOOL_CANDIDATE_FIXTURE_PACKET')
    if (not packet.is_dir() or not (packet / 'request.cbor').is_file()
            or (packet / 'completion.cbor').exists()):
        raise ValueError('packet parent requires one fresh request-bearing packet')
    binary = required_path('TIDEPOOL_CANDIDATE_FIXTURE_ISSUER')
    contract = runner.execution_contract.load_contract(required_path('TIDEPOOL_AUTHORED_FIXTURE_CONTRACT'))
    family = runner.execution_contract.resolve_family(contract, 'packet_helpers')
    if (family['disposition'] != 'support_process' or family['compiler'] != 'owned-rooted'
            or not runner.execution_contract.family_matches(family, options.test_name)):
        raise ValueError('packet child differs from its canonical owned support family')
    # The outer Tasty action also owns finite GHC leaves. Loader injection is
    # never part of this independently issued compiler owner.
    for key in ('LD_PRELOAD', 'LD_AUDIT', 'LD_LIBRARY_PATH', 'TIDEPOOL_EXTRACT_RUNTIME_LIBRARIES'):
        os.environ.pop(key, None)
    return runner.parent_issued_case(str(binary), options.test_name,
        runner.execution_contract.family_requirement(family), packet / 'authored-producer-run')


if __name__ == '__main__':
    try:
        sys.exit(main())
    except (OSError, ValueError, RuntimeError) as error:
        print('packet parent: ' + str(error), file=sys.stderr)
        sys.exit(2)
