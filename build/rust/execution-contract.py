"""Canonical libtest family contracts shared by planning and execution."""

import json
from pathlib import Path
import re
import sys

COMPILERS = frozenset(('none', 'portable', 'rooted', 'owned-rooted'))
ISOLATIONS = frozenset(('process', 'delegated'))
DISPOSITIONS = frozenset(('ordinary', 'manual_measurement', 'support_process'))
ROOTED_RESOURCES = frozenset(('TIDEPOOL_EXTRACT', 'TIDEPOOL_EXTRACT_WORKER',
    'TIDEPOOL_COMPILER_SERVICE_DEPLOYMENT', 'TIDEPOOL_COMPILER_SERVICE_SOURCE_CONFIG'))
# Static fixture settings cannot issue compiler paths or runtime coordinates.
COMPILER_ENV = frozenset((
    'TIDEPOOL_EXTRACT', 'TIDEPOOL_EXTRACT_WORKER', 'TIDEPOOL_COMPILER_DEPLOYMENT',
    'TIDEPOOL_PRELUDE_DIR', 'TIDEPOOL_HASKELL_ACTORS_DIR', 'TIDEPOOL_GHC',
    'TIDEPOOL_COMPILER_SERVICE_DEPLOYMENT', 'TIDEPOOL_COMPILER_SERVICE_SOURCE_CONFIG',
    'TIDEPOOL_COMPILER_SERVICE_SOURCE_CONFIG_SHA256', 'TIDEPOOL_COMPILER_MODULES',
    'TIDEPOOL_PREPARED_ROOT_ENTRY', 'TIDEPOOL_PREPARED_BUILTIN_ENTRIES',
    'TIDEPOOL_EXTRACT_DAEMON_SOCKET', 'TIDEPOOL_RECIPE_WORKSPACE',
    'TIDEPOOL_EXTRACT_REQUIRED_DAEMON_ENDPOINT', 'TIDEPOOL_EXTRACT_NO_DAEMON',
    'LD_LIBRARY_PATH', 'TIDEPOOL_EXTRACT_RUNTIME_LIBRARIES', 'TIDEPOOL_TRANSACTION_GC_DIAGNOSTIC',
))
_ENV_NAME = re.compile(r'[A-Za-z_][A-Za-z0-9_]*')
_SLICE = re.compile(r'[A-Za-z0-9_.@:-]+\.slice')
_FAMILY_NAME = re.compile(r'[A-Za-z0-9][A-Za-z0-9_.-]*')
_REQUIREMENT_KEYS = frozenset(('compiler', 'isolation', 'service_slice', 'resource_env', 'env'))


def validate_requirement(data):
    if not isinstance(data, dict) or set(data) - _REQUIREMENT_KEYS:
        raise ValueError('execution requirement has unknown fields')
    if (not isinstance(data.get('compiler'), str) or data['compiler'] not in COMPILERS
            or not isinstance(data.get('isolation'), str) or data['isolation'] not in ISOLATIONS):
        raise ValueError('execution requirement needs a closed compiler and isolation selection')
    result = {'compiler': data['compiler'], 'isolation': data['isolation']}
    if 'service_slice' in data:
        value = data['service_slice']
        if data['isolation'] != 'delegated' or not isinstance(value, str) or not _SLICE.fullmatch(value):
            raise ValueError('service_slice requires delegated isolation and one systemd slice')
        result['service_slice'] = value
    resources = data.get('resource_env', [])
    if (not isinstance(resources, list) or any(not isinstance(name, str) or not _ENV_NAME.fullmatch(name)
            for name in resources) or len(set(resources)) != len(resources)):
        raise ValueError('execution resource_env names must be valid and unique')
    result['resource_env'] = list(resources)
    environment = data.get('env', {})
    if (not isinstance(environment, dict) or any(not isinstance(name, str) or not _ENV_NAME.fullmatch(name)
            or name in COMPILER_ENV or name == 'PATH' or not isinstance(value, str) or '\0' in value
            for name, value in environment.items())):
        raise ValueError('execution env must map valid noncompiler environment names to strings')
    if set(environment) & set(resources):
        raise ValueError('execution env and resource_env must not select the same key')
    result['env'] = dict(environment)
    return result


def _names(values, description):
    if (not isinstance(values, list) or any(not isinstance(name, str) or not name
            or name.startswith('::') or name.endswith('::') or any(not part for part in name.split('::'))
            for name in values) or len(set(values)) != len(values)):
        raise ValueError(f'{description} must contain unique qualified names')
    return list(values)


def validate_contract(data):
    if (not isinstance(data, dict) or set(data) != {'schema', 'binary', 'families'}
            or type(data.get('schema')) is not int or data['schema'] != 1
            or not isinstance(data.get('binary'), str) or not data['binary']):
        raise ValueError('execution contract requires schema 1, binary and families')
    families = data['families']
    if not isinstance(families, dict) or not families:
        raise ValueError('execution contract needs at least one named family')
    result = {'schema': 1, 'binary': data['binary'], 'families': {}}
    for name, family in families.items():
        if not isinstance(name, str) or not _FAMILY_NAME.fullmatch(name):
            raise ValueError('execution family names must be safe command identifiers')
        if not isinstance(family, dict) or set(family) - (_REQUIREMENT_KEYS | {'members', 'disposition', 'case_timeouts'}):
            raise ValueError(f'{name}: execution family has unknown fields')
        disposition = family.get('disposition')
        if not isinstance(disposition, str) or disposition not in DISPOSITIONS:
            raise ValueError(f'{name}: family disposition must be ordinary, manual_measurement or support_process')
        requirement = validate_requirement({key: value for key, value in family.items() if key in _REQUIREMENT_KEYS})
        members = family.get('members')
        if not isinstance(members, dict) or not members or set(members) - {
                'all', 'root_module', 'modules', 'exact', 'exclude_modules', 'exclude_exact'}:
            raise ValueError(f'{name}: invalid family members')
        if 'all' in members:
            if members != {'all': True} or type(members['all']) is not bool or len(families) != 1:
                raise ValueError('all membership is supported only by one homogeneous family')
            normalized_members = {'all': True}
        else:
            normalized_members = {kind: _names(members.get(kind, []), f'{name} members.{kind}')
                                  for kind in ('modules', 'exact', 'exclude_modules', 'exclude_exact')}
            if 'root_module' in members:
                if type(members['root_module']) is not bool or members['root_module'] is not True:
                    raise ValueError(f'{name}: members.root_module must be true')
                normalized_members['root_module'] = True
            if not (normalized_members.get('root_module') or normalized_members['modules'] or normalized_members['exact']):
                raise ValueError(f'{name}: family needs positive membership')
        if 'all' not in normalized_members:
            modules = normalized_members['modules']
            exact = normalized_members['exact']
            for excluded in normalized_members['exclude_modules']:
                if not (any(excluded == module or excluded.startswith(module + '::')
                            or module.startswith(excluded + '::') for module in modules)
                        or any(test.startswith(excluded + '::') for test in exact)):
                    raise ValueError(f'{name}: exclusion module cannot intersect positive membership: {excluded}')
            for excluded in normalized_members['exclude_exact']:
                if not (excluded in exact or any(excluded.startswith(module + '::') for module in modules)
                        or (normalized_members.get('root_module') and '::' not in excluded)):
                    raise ValueError(f'{name}: exclusion case cannot intersect positive membership: {excluded}')
        normalized = {**requirement, 'disposition': disposition, 'members': normalized_members}
        if 'case_timeouts' in family:
            timeouts = family['case_timeouts']
            if not isinstance(timeouts, dict):
                raise ValueError(f'{name}: case_timeouts must map exact names to seconds')
            for test in _names(list(timeouts), f'{name} case_timeouts'):
                seconds = timeouts[test]
                if type(seconds) not in (int, float) or not 0 < seconds <= sys.float_info.max:
                    raise ValueError(f'{name}: case timeout for {test!r} must be positive and finite')
                if not family_matches(normalized, test):
                    raise ValueError(f'{name}: case timeout outside family membership: {test!r}')
            normalized['case_timeouts'] = dict(timeouts)
        result['families'][name] = normalized
    return result


def _unique_object(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise ValueError(f'duplicate execution contract key: {key}')
        result[key] = value
    return result


def load_contract(path):
    with Path(path).open() as source:
        return validate_contract(json.load(source, object_pairs_hook=_unique_object))


def resolve_family(contract, name=None, *, public_execution=False):
    explicit = name is not None
    if name is None:
        if len(contract['families']) != 1:
            choices = ', '.join('--execution-family ' + family for family in sorted(contract['families']))
            raise ValueError(f'mixed test binary requires a named family: {choices}')
        name = next(iter(contract['families']))
    if name not in contract['families']:
        raise ValueError(f'unknown execution family {name!r}; available: ' + ', '.join(sorted(contract['families'])))
    family = contract['families'][name]
    if public_execution:
        if family['disposition'] == 'support_process':
            raise ValueError(f'support_process family {name!r} requires its owning parent process; direct execution refused')
        if family['disposition'] == 'manual_measurement' and not explicit:
            raise ValueError(f'manual_measurement family {name!r} requires explicit --execution-family {name}')
    return {'name': name, **family}


def family_requirement(family):
    return validate_requirement({key: value for key, value in family.items() if key in _REQUIREMENT_KEYS})


def _module_matches(prefix, name):
    return name.startswith(prefix + '::')


def _positive_match(members, name):
    return (members.get('all', False) or (members.get('root_module', False) and '::' not in name)
            or name in members.get('exact', [])
            or any(_module_matches(prefix, name) for prefix in members.get('modules', [])))


def family_matches(family, name):
    members = family['members']
    return (_positive_match(members, name) and name not in members.get('exclude_exact', [])
            and not any(_module_matches(prefix, name) for prefix in members.get('exclude_modules', [])))


def validate_discovery(contract, names):
    names = list(names)
    if len(names) != len(set(names)):
        raise ValueError('duplicate discovered libtest names')
    discovered = set(names)
    for family_name, family in contract['families'].items():
        stale_timeouts = sorted(family.get('case_timeouts', {}).keys() - discovered)
        if stale_timeouts:
            raise ValueError(f'{family_name}: stale case_timeouts: {stale_timeouts!r}')
        members = family['members']
        for prefix in members.get('modules', []):
            if not any(_module_matches(prefix, name) for name in names):
                raise ValueError(f'{family_name}: stale members.modules: {prefix!r}')
        if members.get('root_module') and not any('::' not in name for name in names):
            raise ValueError(f'{family_name}: stale members.root_module')
        for kind in ('exact', 'exclude_exact'):
            stale = sorted(set(members.get(kind, [])) - discovered)
            if stale:
                raise ValueError(f'{family_name}: stale members.{kind}: {stale!r}')
        for kind in ('exclude_exact', 'exclude_modules'):
            for selector in members.get(kind, []):
                matched = [name for name in names if name == selector] if kind == 'exclude_exact' else [
                    name for name in names if _module_matches(selector, name)]
                if not matched or not any(_positive_match(members, name) for name in matched):
                    raise ValueError(f'{family_name}: unused members.{kind}: {selector!r}')
    assignment = {}
    for name in names:
        owners = [family for family, requirement in contract['families'].items() if family_matches(requirement, name)]
        if len(owners) != 1:
            raise ValueError(f'discovered test {name!r} must match exactly one family; matched {owners!r}')
        assignment[name] = owners[0]
    return assignment


def declared_environment_names(contract):
    """Known input names to scrub; no unselected input is resolved or bound."""
    return {key for family in contract['families'].values()
            for key in [*family['resource_env'], *family['env']]}
