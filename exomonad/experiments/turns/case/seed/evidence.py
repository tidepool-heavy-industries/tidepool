"""Offline acceptance for a single exact Buck test. Both samples are valid."""


def accepts(binary: str, test: str, receipt: object) -> bool:
    """Given nonempty binary and test names, return True only for a matching pass.

    Require a version 2 receipt with that exact test name and passed=true.
    Its execution object must satisfy all of the following.

    * schema=1, binary_contract exactly binary, execution_family pure or owned
    * status finished, exit_code=0, libtest_passed=true
    * executed_test_count=passed_test_count=1, failed_test_count=ignored_test_count=0
    * process_cleanup_status confirmed, compiler_cleanup_observation_complete=true
    * hosted_cleanup_status and compiler_cleanup_status each confirmed or
      not_observed. For owned, compiler_cleanup_status must be confirmed.

    Use strict JSON types including integers distinct from booleans and floats.
    Ignore unrelated fields, including diagnostic_evidence_complete. Return
    False for missing or malformed evidence. The input may be any decoded JSON.
    """
    raise NotImplementedError
