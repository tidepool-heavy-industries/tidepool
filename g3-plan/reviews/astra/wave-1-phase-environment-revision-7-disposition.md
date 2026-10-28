# Revision 7: release the first implementation checkpoint

Revision 7 closes R6-ASTRA-01 through R6-ASTRA-03. The coordinator accepts its
owner contracts with the narrow R7-ASTRA-01 correction below, now incorporated
in [the shared design](../argon/wave-1-phase-environment-response.md).
Task 1.3 resumes at its first concrete interface/consumer checkpoint. This is
neither acceptance of the implementation nor permission to skip its deletion
and compositional gates.

Source baseline: Bash `90d1e84d41b0f089c26bc1b09502a74ede4ea1d5`.
Independent pre-amendment review:
`/srv/swarm/evidence/inanna/g3-wave2-20261027/bash-revision7-review.md`.
That reviewed document's SHA-256 was
`462f3020a0d592e2f618763ae6e53acac320d66a223686a32726a2939f9e211e`.

## Accepted corrections

Checked Session inputs hydrate once; legacy Session inputs inject once and then
retain the resulting captures. Neither route issues an allocation and then
replaces it through the other acquisition path. Available ordinary homes become
installed before a new lazy details knot is tied. Product lookup preserves the
real alias authentication, verified bytes and closure row representation.

## R7-ASTRA-01: decoded TYPE must not recover preference from bare HPT membership

The remaining `DecodedTypeInterface` branch left the environment unchanged when
`phaModuleHomes` had no entry. The existing `hydrateOriginalInterfaces` shortcut
(`ExactHydration.hs:1830–1834`) would then reuse any matching nonzero owner/hash
HMI. `makeHydratedOriginalInterface` and `advancePhaseHomeAuthority` would promote
that unlisted home, including its old lazy knot, to installed phase authority.
This defeats the explicit owner roster even though the interface bytes match.

The correction is confined to phase hydration of the demanded owner. If no
phase owner admits reuse, check any same-name existing HMI for full module,
ordinary source kind and hash agreement, refuse a conflict, and exclude that
matching unlisted HMI from the initial knot environment. The shared hydration
algorithm then constructs fresh details against the selected dependency
environment with an empty linkable. Do not remove unrelated homes, strip
Make-owned boot homes, or change generic non-phase reuse policy. Admitted
Installed/Available rows continue through pre-knot selection as specified.

The implementation may express this as an explicit reuse decision inside the
shared hydrator instead of a preliminary HPT removal; it must not add a second
hydration implementation or another fallback map. A matching hash authenticates
bytes, not an existing details knot's captured environment.

Pair the absent-home test with an unlisted matching-HMI test. Demand a dependent
unfolding through the returned phase handle and distinguish reuse of the old
knot from fresh hydration; do not merely assert a different pointer or map key.
Retain mismatch refusal and generic-caller controls.

## First implementation boundary and ownership

One writer owns `ExactHydration.hs` and the corresponding `GhcPipeline.hs`
issuer/consumer migration, with necessary declared test/build inputs. First
submit opaque phase authority and selected-handle changes through one real
compiler-phase consumer, compile production and affected tests, and show the
ownership/deletion boundary before broad call-site migration. A helper used only
by a new test is insufficient. Any temporarily surviving old routes must be
listed as incomplete migration, never accepted as the final parcel.

The next steps remain the closed phase interpreter across World/Session/ordinary
regimes, completed World source provenance, typed outer refusal, and deletion of
the obsolete hook/classifier routes. Keep Make SOURCE reties, executable
linkables, single Session allocation and final environment cleanup in the same
consumer review. Run the three discriminating gates before proposing a joined
acceptance. Hosted qualification stays deferred.

No new implementation is authorized for BA-03 by this disposition. BA-04/05 are
separate error-preserving owner migrations requiring their own concrete consumer
check; the active runtime child-transport writer is not expanded to cover them.
