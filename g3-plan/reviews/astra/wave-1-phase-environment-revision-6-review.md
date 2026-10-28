# Revision 6: preserve the actual allocation and installation transitions

Disposition: the three intended corrections are accepted, but the concrete
Session and absent-home transitions below still contradict them. Task 1.3 stays
paused at `90d1e84d41b0f089c26bc1b09502a74ede4ea1d5` until these narrow contracts
are corrected. This does not reopen the compiler inventory or runtime design.

Reviewed [Argon Revision 6](../argon/wave-1-phase-environment-response.md) against
that exact Bash checkout. Its reviewed document SHA-256 is
`1f134d4a1d64a2058432f5f35c15ba2cfce307c071f93aee32b8834d4917cc4a`.
Independent hydration review:
`/srv/swarm/evidence/inanna/g3-wave2-20261027/bash-revision6-review.md`.
This is source/design review, not an executed test result.

## Accepted boundary

- Preference authority comes from admitted compiler homes, not all HPT entries.
- World cold/warm acquisition now threads the resulting environment rather than
  restarting from an earlier base authority.
- Verified alias selection and captured interface bytes remain part of product
  lookup. Session allocation checks belong in IO against the actual capture.
- The completed World import basis remains the source-provenance owner; broad
  TYPE custody does not grant independent lexical visibility.

## R6-ASTRA-01: Session must allocate each value interface once

Revision 6 section 2.4B hydrates or installs value homes and then calls
`injectSessionScopeWithCaptures` in both Session branches. That is not an
environment-only transition. In `Session.hs:445–473`, `injectSessionBody` decodes
the bytes, constructs a new `ModIface`/`HomeModInfo`, and replaces the HPT entry;
`captureInjectedSessionInterface` at 429–436 captures that new allocation.
Updating only `phaEnvironment` leaves earlier captures and hydrated handles
describing the displaced allocation. The proposed StableName validation then
refuses, or an unchecked consumer uses stale ownership.

Preserve the two real acquisition paths in `GhcPipeline.hs:11120–11147`:

1. Checked exact input: select authenticated captured inputs, hydrate once under
   the current phase authority, install their lexical view, and carry the resulting
   handle/environment. Do not then perform file-backed Session injection.
2. Legacy Session input: selectively inject the needed values once **first**,
   obtaining that environment and its captures. Select dependencies and retain
   products from those captures, then install the lexical view and advance the
   phase authority. Do not first issue a competing value allocation.

Keep the chronological Lib/Val dependency selection. An environment updater
cannot treat an operation that replaces HPT homes as merely a flag/Finder update.
Test the existing checked-value and legacy-value consumers, including the next
consumer of the captured allocation, rather than only checking equal hashes.

## R6-ASTRA-02: a selected phase home must actually be installed before knot tying

In section 2.3, `restoreAuthoritativeHomeAndClassify` on an absent, ordinary,
non-SOURCE-dependent home during either frontend inserts `PhaseOrdinaryHome
cleanHome` into `phaModuleHomes` but deliberately leaves the HPT unchanged.
Section 2.2's `selectPreKnotCompletedHome` subsequently finds that map entry and
returns `(env, present)` without installing `present`.

This is a concrete mismatch between admitted backing and installed phase state:
the returned selected HMI may be absent from the environment captured by the
new lazy knot. Preserve the distinction rather than assuming the map implies
HPT presence. At the demanded hydration boundary, install the validated selected
home into the actual current HPT before knot construction; absence must produce
an empty linkable. Do not eagerly install unrelated roster entries during Make.
Alternatively, keep absent backing out of the installed-home preference map and
let the existing demanded admission install it. Choose one contract and make
the issuer and consumer agree; no additional fallback registry is needed.

The real acceptance case is an admitted ordinary home absent from the incoming
frontend HPT and then demanded through support hydration. Observe its dependency
unfolding through the returned phase handle; a map-membership assertion cannot
prove that the knot captured the correct environment.

## R6-ASTRA-03: retain the real product selection algorithm and row shape

This is a source-fidelity correction, not a new architecture question. The two
helpers in `ExactHydration.hs:534,546` return different payload types. The sketch
cannot bind either result to a common `verified` value as written. Preserve the
existing algorithm at `ExactHydration.hs:1801–1815`: authenticate the requested
alias with the appropriate selector, obtain `VerifiedExactInterface` from
`closureSelectionInputs` by exact owner, then project the selected HMI from the
phase handle. `installLexicalInterfaces` still needs the verified bytes.

Also preserve the actual closure representation at `ExactHydration.hs:1629–1636`:
each row is `(VerifiedHydratedInterface, [ExactIfaceArtifact])`. Compiler ownership
is inside `VerifiedHydratedInterface`; the second row field is the alias list.
The restore/bind sketches currently pattern-match it as compiler ownership, and
omit the HMI payload on `UnownedThinHomeInterface`. Correct those matches against
the existing representation rather than changing the closure's ownership model
to fit pseudocode.

## Bounded buttressing disposition

[Argon's audit](../argon/buttressing-code-smell-audit.md) correctly retracts broad
fallback, optional-display, hex and partial-lookup claims where issuer invariants
already guard the consumer. Our R1 trace independently agrees; it does not
justify a repair simply because a fallback exists.

BA-03 needs a narrower claim before implementation. The error-erasing expression
and raw admission routes are live, but the cited duplicate-Done example builds
internal `DefinitionFacts` that do not pass normal `PreparedProgram` constructor
identity validation. Separate Done/Suspended declarations do not yet establish
a valid executable selected-closure counterexample. Joining every retained
program can also impose global uniqueness where the system permits alternative
owners in custody. Establish the actual selected closure and its admission law
before copying the certified path's all-program scan into the other routes.

Evidence: `/srv/swarm/evidence/inanna/g3-wave2-20261027/buttressing-settled-facts-review.md`.
No BA-03 repair is dispatched. BA-01 belongs at Task 1.3's outer typed refusal
boundary if its trace is confirmed; BA-02 follows the planned deletion. BA-04/05
remain separate API/consumer checks, not additions to the active child-transport
writer. If error-preserving return types are required, migrate the owning API and
its consumers instead of adding a parallel `try_*` route with an error-erasing
fallback left in place.
