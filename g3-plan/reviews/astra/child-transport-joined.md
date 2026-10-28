# Checked child transport: joined parcel

Joined `756e37c7f80383975dc7d770165dc1de9f24f871` (worker merged base
`e558ef5b6c9151d33c1722e69dde1a2b51d3b7f9`, including prerequisite `c224c6de0a`)
as `0007e97b0ba298ed5a3d14fdb81a2a2e821f7360`. Direct coordinator review and
independent final review found no remaining scoped blocker.

1. **Owner and real consumer:** Root checked items retain affine completion;
   Scope/Green callbacks carry borrowed identity through the actual actor
   decoders and scoped entry. The current cell lease preserves prefix lifetime.
   Return capture validates its exact requester against the private issuer.
2. **Deletions:** No `resume_superseded_classified`, `resume_superseded_value`,
   `accept_retired_return`, or `ensure_parent_parked` remains. Child execution
   does not issue a second completion obligation or infer parent authority.
3. **Executed discrimination:** 15 runtime controls and two actual actor
   Scope/Green controls passed at the final worker tip, with compiler/process
   cleanup confirmed. They exercise stale/crossed identities, reentry, nested
   callbacks, the completed-parent Green window and post-native disposal.
4. **Evidence:** Exact commands, counts and hashes are in
   `/srv/swarm/evidence/inanna/g3-wave2-20261027/child-transport/FINAL-HANDOFF.json`.
   Runtime artifact: `7b38ae141ed17b5f40168b2eb11a1218d10d4976cbd13a0a828d9907147e5a82`.
   Actor artifact: `c22483f5c3d1aac37354f8e3148f411835d23bd1056bea756f8a145e85efd1a8`.
   Runtime/actor test targets and host production/test consumers compiled.

The join differs from the tested candidate only in plan documents and the
separately tested qualification policy/test. Runtime sources, generated target
inputs and consumer sources are unchanged; no identical behavioral rerun is
claimed. Strict integration status still reports `local_main_missing`; selected
Harness pins agree and no tracking refs were altered.

This accepts the child-transport parcel, not Epic 2 or hosted qualification.
Full-Forest bootstrap remains unqualified. One runtime report truncated detailed
timing records (196 observed, 187 retained); execution counts and cleanup evidence
are complete, and no performance conclusion is made. The generic rooted-entry
input leak remains a separate follow-up. No hosted later-item retirement exploit
was demonstrated. The worker's idle daemon was stopped and outputs retained;
its recorder exited 2 after successful stop, as recorded in the handoff.
