# Contributor workflow

For this crate's ownership boundaries and invariants, see [CLAUDE.md](CLAUDE.md).

Use `just tests tidepool-runtime` to find the owning unit or integration target.
For example, `just test //tidepool/runtime:session --exact FULL_TEST_NAME`
runs one session integration case. Compile changed consumers and exercise
relevant rejection, uncertainty, cancellation, and stale settlement paths.

Recovery controls must persist the interface closure from the issued compiler
context. Native products and their own canonical companions do not enumerate
interface-only dependencies. When narrowing a recovery fixture, pair a successful
complete-closure round trip with a typed refusal after omitting a required
interface; do not infer closure completeness from native owner counts.

Compiler-free fixtures still require canonical source admission for native
installation and binding publication. Keep the original lease explicit in the
test and enter the production source transaction; an absent compiler worker
never supplies runtime authority. Maintain the `runtime_admission_tests`
selection in `tidepool/runtime/BUCK` and run it with
`just test //tidepool/runtime:runtime_admission_tests`.
