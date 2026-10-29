"""One generated family roster for one linked native test harness."""

def _test_execution_contract_impl(ctx):
    output = ctx.actions.write("test-execution-contract.json", ctx.attrs.requirements_json)
    return [DefaultInfo(default_output = output)]

test_execution_contract = rule(
    impl = _test_execution_contract_impl,
    attrs = {"requirements_json": attrs.string()},
)
