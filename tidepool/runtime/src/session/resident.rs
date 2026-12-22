//! Resident prepared-STG sessions.
//!
//! Each turn installs or reuses a prepared program in one long-lived machine.
//! Completed turns return the machine to the session; suspended turns park a
//! rooted continuation while later turns and other resumptions remain usable.
//! The machine moves to an evaluation thread only for the duration of an entry.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering};
use std::sync::{Arc, Weak};

use parking_lot::Mutex;

use tidepool_bridge::HaskellValue;
use tidepool_codegen::binding_table::{BindingEntry, BoundValue};
use tidepool_codegen::prepared_program::{
    session_var_id, ImageRegistry, Parcel, PreparedHandle, PreparedOuter, PreparedResult, ProgramId,
};
use tidepool_repr::execution_schema::{
    JsonLayout, PreparedProgram, RuntimeRep, SymbolIdentity, TypeIdentity,
};
use tidepool_repr::shared_union::{SharedUnion, SharedUnionStats};

pub use super::admission::ChildBorrowKind;
use super::admission::{
    CheckedCaptureTicket, CheckedItemBorrow, CheckedTurnCompletion, RunningCheckedTicket,
};
pub use super::prepared::{CheckedImageRequest, CheckedItemImages};
use super::prepared::{
    NativeImageBundle, NativeImagePlan, ParkPolicy, PreparedRuntimeError, PreparedSettlement,
    HOME_UNIT,
};
use super::turn::{TurnCode, TurnPurpose};
use tidepool_codegen::suspension::{ContinuationId, RealmId, ValueHandle};
use tidepool_effect::dispatch::{
    request_constructor, DeferredEffect, DispatchEffect, EffectContext, EffectDispatch, Response,
};
use tidepool_effect::error::EffectError;
use tidepool_effect::{EffectRunPolicy, LivePayloadPolicy};
use tidepool_repr::{
    BindingName, DataConId, DataConTable, Generation, MonotonicIdIssuer, SessionModule,
    SessionVarId,
};

use crate::render::EvalResult;
use crate::timing;
use crate::{RuntimeError, YieldSite, YieldSiteCollision, EVAL_STACK_SIZE};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HiddenHostBinding {
    Generic,
    /// Issued only while installing a globally fresh private host input ID.
    PrivateInput,
}

enum ResidentResumeInput {
    Response(Response),
    Handle(ValueHandle),
    FramedHandle {
        handle: ValueHandle,
        constructor: tidepool_repr::DataConId,
        prefix: Vec<HaskellValue>,
    },
    NestedHandle {
        handle: ValueHandle,
        constructors: Vec<DataConId>,
    },
    FramedHandleSources {
        handle: ValueHandle,
        constructor: tidepool_repr::DataConId,
        prefix: Vec<Box<dyn tidepool_bridge::ToHaskell + Send>>,
    },
}

/// Immutable compiler provenance that travels with live Haskell programs.
/// Sites are globally stable, while the map makes accidental hash collisions
/// loud before a continuation can be resumed against the wrong type.
#[derive(Clone, Debug, Default)]
pub struct ProgramProvenance {
    sites: BTreeMap<u64, YieldSite>,
    fresh_completion_sites: std::collections::BTreeSet<u64>,
    source_originals: Vec<super::RuntimePublishedSource>,
    native_sites: tidepool_toolchain::checked_cell::SelectedNativeSites,
    // Authentication follows the original compiler bundle through owned roots.
    // Public metadata construction alone cannot authorize a host input mount.
    authenticated_inputs: BTreeMap<u64, AuthenticatedInputContext>,
    original_sources: NativeSourceCustody,
}

/// Actual runtime source custody is independent of semantic compiler equality.
/// Unknown retains every known contributor and cannot be repaired by a later merge.
#[derive(Clone, Debug)]
enum RuntimeSourceOrigin {
    Known(Arc<super::RuntimeOriginalSource>),
    Ambiguous(Vec<Arc<super::RuntimeOriginalSource>>),
    Unknown(Vec<Arc<super::RuntimeOriginalSource>>),
}

impl RuntimeSourceOrigin {
    fn known(&self) -> &[Arc<super::RuntimeOriginalSource>] {
        match self {
            Self::Known(source) => std::slice::from_ref(source),
            Self::Ambiguous(sources) | Self::Unknown(sources) => sources,
        }
    }

    fn require_unique(
        &self,
        site: u64,
    ) -> Result<Arc<super::RuntimeOriginalSource>, ResidentError> {
        match self {
            Self::Known(source) => Ok(source.clone()),
            Self::Ambiguous(sources) => Err(ResidentError::AmbiguousOriginalSource {
                site,
                origins: sources.len(),
            }),
            Self::Unknown(sources) => Err(ResidentError::MissingOriginalSource {
                site,
                known_origins: sources.len(),
            }),
        }
    }
}

#[derive(Default)]
struct RuntimeSourceAccumulator {
    unknown: bool,
    // Identities are operation-local; each address remains backed by its Arc.
    sources: BTreeMap<usize, Arc<super::RuntimeOriginalSource>>,
}

impl RuntimeSourceAccumulator {
    fn observe(&mut self, origin: &RuntimeSourceOrigin) {
        self.unknown |= matches!(origin, RuntimeSourceOrigin::Unknown(_));
        for source in origin.known() {
            self.sources
                .entry(Arc::as_ptr(source) as usize)
                .or_insert_with(|| source.clone());
        }
    }

    fn finish(self) -> RuntimeSourceOrigin {
        let mut sources = self.sources.into_values().collect::<Vec<_>>();
        if self.unknown {
            RuntimeSourceOrigin::Unknown(sources)
        } else if sources.len() == 1 {
            RuntimeSourceOrigin::Known(sources.pop().expect("one source"))
        } else {
            RuntimeSourceOrigin::Ambiguous(sources)
        }
    }
}

/// Source authority captured by the actual compiler operation before END.
/// Sealed native membership subsequently selects the sites it can describe.
#[derive(Clone, Debug)]
pub(super) struct CapturedSourceOrigin(Arc<super::RuntimeOriginalSource>);

impl CapturedSourceOrigin {
    pub(super) fn from_runtime_targets(targets: &crate::RuntimePreparedTargets) -> Self {
        Self(targets.source.clone())
    }

    pub(super) fn capture(
        source: &super::RuntimeSourceCompilerTransaction,
    ) -> Result<Self, super::SourceAdmissionError> {
        source.admitted_original_source().map(Self)
    }

    pub(super) fn admit_install(
        &self,
        transaction: &super::RuntimeSourceCompilerTransaction,
        target: Option<Arc<super::RuntimeLexicalScopeLease>>,
    ) -> Result<(), super::SourceAdmissionError> {
        transaction.admit_original(&self.0, target)
    }

    // A closed selection lends only definitions that its native batch is
    // about to instantiate freshly. Existing physical imports
    // retain their own ProgramFacts in the batch installer.
    pub(super) fn for_closed_definition(
        &self,
        definition: super::prepared::ClosedNativeDefinition<'_>,
    ) -> NativeSourceCustody {
        NativeSourceCustody::from_facts(
            definition
                .sites()
                .iter()
                .map(|site| (site.site, RuntimeSourceOrigin::Known(self.0.clone())))
                .collect(),
        )
    }

    pub(super) fn for_closed_package_definition(
        &self,
        definition: super::prepared::ClosedPackageDefinition<'_>,
    ) -> NativeSourceCustody {
        NativeSourceCustody::from_facts(
            definition
                .sites()
                .iter()
                .map(|site| (site.site, RuntimeSourceOrigin::Known(self.0.clone())))
                .collect(),
        )
    }

    pub(super) fn for_current_target(
        &self,
        target: tidepool_toolchain::artifacts::PhysicalCurrentNativeTarget<'_>,
    ) -> NativeSourceCustody {
        NativeSourceCustody::from_facts(
            target
                .sites()
                .map(|site| (site, RuntimeSourceOrigin::Known(self.0.clone())))
                .collect(),
        )
    }

    pub(super) fn for_current_group(
        &self,
        group: tidepool_toolchain::artifacts::PhysicalCurrentNativeGroup<'_>,
    ) -> NativeSourceCustody {
        NativeSourceCustody::from_facts(
            group
                .sites()
                .map(|site| (site, RuntimeSourceOrigin::Known(self.0.clone())))
                .collect(),
        )
    }
}

/// Runtime ownership paired with one exact authored Original acquisition.
/// This retains source authority only, never a lexical lease or compiled turn.
#[derive(Debug)]
pub(super) struct AuthoredNativeSource {
    selection: tidepool_toolchain::artifacts::AuthoredNativeSourceSelection,
    origin: CapturedSourceOrigin,
}

impl AuthoredNativeSource {
    pub(super) fn from_checked_declaration(
        admission: &super::RuntimeCheckedItemAdmission,
    ) -> Result<Arc<Self>, SessionError> {
        let declaration = admission
            .item()
            .planned_declaration()
            .ok_or(SessionError::StaleStagedDeclaration)?;
        Ok(Arc::new(Self {
            selection: declaration.native_source_selection()?,
            origin: admission.prefix().captured_source_origin().clone(),
        }))
    }
}

/// Persistent declaration custody. Equal compiler bindings can retain distinct
/// runtime origins; only the selected physical group can choose a candidate.
#[derive(Clone, Debug, Default)]
pub(crate) struct HistoricalNativeSources {
    published: imbl::Vector<super::RuntimePublishedSource>,
    rows: imbl::OrdMap<
        tidepool_toolchain::artifact_inventory::ArtifactBinding,
        imbl::Vector<Arc<AuthoredNativeSource>>,
    >,
}

impl HistoricalNativeSources {
    pub(super) fn retain_publication(&mut self, source: &super::RuntimePublishedSource) {
        let Some(origin) = &source.origin else { return };
        if !self.published.iter().any(|held| {
            held.origin
                .as_ref()
                .is_some_and(|other| Arc::ptr_eq(origin, other))
                && source.selection.same_publication_birth(&held.selection)
        }) {
            self.published.push_back(source.clone());
        }
    }

    pub(super) fn selected_publications(
        &self,
        selected: &[Arc<tidepool_toolchain::artifacts::PublishedSourceOriginalSelection>],
    ) -> Vec<super::RuntimePublishedSource> {
        let mut forwarded = Vec::new();
        for source in selected {
            let before = forwarded.len();
            for held in &self.published {
                if source.same_publication_birth(&held.selection) {
                    forwarded.push(super::RuntimePublishedSource {
                        selection: source.clone(),
                        origin: held.origin.clone(),
                    });
                }
            }
            if before == forwarded.len() {
                forwarded.push(source.clone().into());
            }
        }
        forwarded
    }

    pub(super) fn insert(&mut self, source: Arc<AuthoredNativeSource>) {
        let binding = source.selection.binding();
        let mut candidates = self.rows.get(&binding).cloned().unwrap_or_default();
        if !candidates.iter().any(|held| Arc::ptr_eq(held, &source)) {
            candidates.push_back(source);
            self.rows.insert(binding, candidates);
        }
    }

    pub(super) fn for_declaration(
        &self,
        declaration: &tidepool_toolchain::declaration_join::CertifiedAuthoredDeclaration,
    ) -> Result<Arc<AuthoredNativeSource>, SessionError> {
        let selection = declaration.native_source_selection()?;
        let candidates = self
            .rows
            .get(&selection.binding())
            .ok_or(SessionError::StaleStagedDeclaration)?;
        let mut selected: Option<&Arc<AuthoredNativeSource>> = None;
        for candidate in candidates {
            if !selection.same_issuance(&candidate.selection) {
                continue;
            }
            if selected.is_some_and(|held| !Arc::ptr_eq(&held.origin.0, &candidate.origin.0)) {
                return Err(SessionError::StaleStagedDeclaration);
            }
            selected = Some(candidate);
        }
        selected
            .cloned()
            .ok_or(SessionError::StaleStagedDeclaration)
    }

    pub(super) fn select(
        &self,
        group: &tidepool_toolchain::artifacts::PhysicalHistoricalNativeGroup<'_>,
        selected: &[super::RuntimePublishedSource],
    ) -> HistoricalNativeSourceChoice {
        let sites: Vec<_> = group.sites().collect();
        let mut originals = Vec::new();
        if sites.is_empty() {
            return HistoricalNativeSourceChoice { originals, sites };
        }
        if let Some(candidates) = self.rows.get(&group.binding()) {
            for candidate in candidates {
                if candidate.selection.admits(group)
                    && !originals
                        .iter()
                        .any(|source| Arc::ptr_eq(source, &candidate.origin.0))
                {
                    originals.push(candidate.origin.0.clone());
                }
            }
        }
        for published in selected {
            if let Some(origin) = &published.origin {
                if group.supplied_by(&published.selection)
                    && !originals.iter().any(|held| Arc::ptr_eq(held, origin))
                {
                    originals.push(origin.clone());
                }
            }
        }
        HistoricalNativeSourceChoice { originals, sites }
    }
}

/// A selected physical definition may have no recorded source or conflicting
/// runtime origins. Anchored code keeps its existing facts without consuming it.
pub(super) struct HistoricalNativeSourceChoice {
    originals: Vec<Arc<super::RuntimeOriginalSource>>,
    sites: Vec<u64>,
}

impl HistoricalNativeSourceChoice {
    pub(super) fn original(
        &self,
    ) -> Result<Option<&Arc<super::RuntimeOriginalSource>>, PreparedRuntimeError> {
        match self.originals.as_slice() {
            [] => Ok(None),
            [source] => Ok(Some(source)),
            _ => Err(PreparedRuntimeError::certified_target_owners()),
        }
    }

    pub(super) fn needs_source(&self) -> bool {
        !self.sites.is_empty()
    }

    pub(super) fn custody(&self) -> Result<Option<NativeSourceCustody>, PreparedRuntimeError> {
        if self.sites.is_empty() {
            return Ok(Some(NativeSourceCustody::default()));
        }
        Ok(self.original()?.map(|source| {
            NativeSourceCustody::from_facts(
                self.sites
                    .iter()
                    .map(|site| (*site, RuntimeSourceOrigin::Known(source.clone())))
                    .collect(),
            )
        }))
    }
}

/// Immutable per-site original-source custody shared with actual native owners.
/// It retains no lexical roots, compiled turn, renderer or mutable session state.
#[derive(Clone, Debug, Default)]
pub(crate) struct NativeSourceCustody {
    facts: SharedUnion<BTreeMap<u64, RuntimeSourceOrigin>>,
}

impl NativeSourceCustody {
    fn from_facts(facts: BTreeMap<u64, RuntimeSourceOrigin>) -> Self {
        Self {
            facts: if facts.is_empty() {
                SharedUnion::empty()
            } else {
                SharedUnion::from_leaf(facts)
            },
        }
    }

    pub(super) fn union_many<'a>(sources: impl IntoIterator<Item = &'a Self>) -> Self {
        Self {
            facts: SharedUnion::union_many(sources.into_iter().map(|source| &source.facts)),
        }
    }

    fn collect_facts(
        &self,
        wanted: Option<&std::collections::BTreeSet<u64>>,
    ) -> BTreeMap<u64, RuntimeSourceOrigin> {
        let mut collected = BTreeMap::<u64, RuntimeSourceAccumulator>::new();
        SharedUnion::visit_leaves_many([&self.facts], |leaf| {
            let mut observe = |site, origin: &RuntimeSourceOrigin| {
                collected.entry(site).or_default().observe(origin);
            };
            if let Some(wanted) = wanted.filter(|wanted| wanted.len() < leaf.len()) {
                for site in wanted {
                    if let Some(origin) = leaf.get(site) {
                        observe(*site, origin);
                    }
                }
            } else {
                for (site, origin) in leaf {
                    if wanted.is_none_or(|wanted| wanted.contains(site)) {
                        observe(*site, origin);
                    }
                }
            }
        });
        collected
            .into_iter()
            .map(|(site, origins)| (site, origins.finish()))
            .collect()
    }

    fn lookup(&self, sites: impl IntoIterator<Item = u64>) -> BTreeMap<u64, RuntimeSourceOrigin> {
        let wanted = sites.into_iter().collect::<std::collections::BTreeSet<_>>();
        if wanted.is_empty() {
            return BTreeMap::new();
        }
        let mut found = self.collect_facts(Some(&wanted));
        for site in wanted {
            found
                .entry(site)
                .or_insert_with(|| RuntimeSourceOrigin::Unknown(Vec::new()));
        }
        found
    }

    fn complete_keys(&mut self, sites: impl IntoIterator<Item = u64>) {
        let wanted = sites.into_iter().collect::<std::collections::BTreeSet<_>>();
        if wanted.is_empty() {
            return;
        }
        let mut present = std::collections::BTreeSet::new();
        SharedUnion::visit_leaves_many([&self.facts], |leaf| {
            if wanted.len() < leaf.len() {
                present.extend(
                    wanted
                        .iter()
                        .filter(|site| leaf.contains_key(site))
                        .copied(),
                );
            } else {
                present.extend(leaf.keys().filter(|site| wanted.contains(site)).copied());
            }
        });
        let missing = wanted
            .difference(&present)
            .map(|site| (*site, RuntimeSourceOrigin::Unknown(Vec::new())))
            .collect();
        self.merge(&Self::from_facts(missing));
    }

    #[cfg(test)]
    fn is_empty(&self) -> bool {
        self.facts.is_empty()
    }

    #[cfg(test)]
    fn replace_origin(&mut self, site: u64, origin: RuntimeSourceOrigin) {
        let mut facts = self.collect_facts(None);
        facts.insert(site, origin);
        *self = Self::from_facts(facts);
    }

    pub(super) fn structural_stats_many<'a>(
        sources: impl IntoIterator<Item = &'a Self>,
    ) -> (SharedUnionStats, usize) {
        let mut site_facts = 0;
        let stats = SharedUnion::visit_leaves_many(
            sources.into_iter().map(|source| &source.facts),
            |leaf| site_facts += leaf.len(),
        );
        (stats, site_facts)
    }

    pub(super) fn same_selected_acquisitions(&self, other: &Self) -> bool {
        let left = self.collect_facts(None);
        let right = other.collect_facts(None);
        left.len() == right.len()
            && left.iter().all(|(site, source)| {
                right
                    .get(site)
                    .is_some_and(|held| source.same_selected_acquisitions(held))
            })
    }

    pub(super) fn unknown(sites: impl IntoIterator<Item = u64>) -> Self {
        Self::complete(sites, BTreeMap::new())
    }

    fn complete(
        sites: impl IntoIterator<Item = u64>,
        pending: BTreeMap<u64, RuntimeSourceOrigin>,
    ) -> Self {
        let mut sources = Self::from_facts(pending);
        sources.complete_keys(sites);
        sources
    }

    pub(super) fn select(&self, sites: impl IntoIterator<Item = u64>) -> Self {
        Self::from_facts(self.lookup(sites))
    }

    pub(super) fn merge(&mut self, other: &Self) {
        *self = Self::union_many([&*self, other]);
    }

    fn source(&self, site: u64) -> RuntimeSourceOrigin {
        self.lookup([site]).remove(&site).expect("requested site")
    }

    pub(super) fn require_unique(
        &self,
        site: u64,
    ) -> Result<Arc<super::RuntimeOriginalSource>, ResidentError> {
        self.source(site).require_unique(site)
    }
}

impl RuntimeSourceOrigin {
    fn same_selected_acquisitions(&self, other: &Self) -> bool {
        if std::mem::discriminant(self) != std::mem::discriminant(other)
            || self.known().len() != other.known().len()
        {
            return false;
        }
        let owners = other
            .known()
            .iter()
            .map(Arc::as_ptr)
            .collect::<HashSet<_>>();
        self.known()
            .iter()
            .all(|source| owners.contains(&Arc::as_ptr(source)))
    }
}

/// Compiler-selected immutable facts. No runtime execution owner or renderer
/// is retained here; each installation creates its own execution observation.
#[derive(Debug, Default)]
pub(super) struct CompiledProvenancePlan {
    sites: BTreeMap<u64, YieldSite>,
    fresh_completion_sites: std::collections::BTreeSet<u64>,
    source_originals: Vec<Arc<tidepool_toolchain::artifacts::PublishedSourceOriginalSelection>>,
    native_sites: tidepool_toolchain::checked_cell::SelectedNativeSites,
    authenticated_inputs: BTreeMap<
        u64,
        (
            Arc<tidepool_toolchain::declaration_join::SelectedTypeInterfaces>,
            [u8; 32],
        ),
    >,
    execution_source: Option<tidepool_toolchain::declaration_join::OriginalExecutionSource>,
}

impl CompiledProvenancePlan {
    pub(super) fn build(code: &TurnCode<'_>) -> Result<Self, ResidentError> {
        let mut provenance = Self {
            sites: ProgramProvenance::from_sites(&code.sites)?.sites,
            ..Self::default()
        };
        let certification = code.certification.as_ref().as_ref();
        if let Some((original_source, issued_sites, source_originals)) = code
            .original_source_observations()
            .map_err(SessionError::Compile)?
        {
            provenance.source_originals = source_originals.to_vec();
            provenance.fresh_completion_sites.extend(
                code.prepared()
                    .sites()
                    .iter()
                    .filter(|site| {
                        site.inputs.is_empty()
                            && provenance.sites.get(&site.site).is_some_and(|observed| {
                                observed.inputs.is_empty()
                                    && observed.origin == site.origin
                                    && observed.ordinal == site.ordinal
                            })
                    })
                    .map(|site| site.site),
            );
            provenance.execution_source = Some(original_source.execution());
            // Site observations and installed native custody can include
            // earlier entries. A typed target retains its exact issued closure.
            let mut selected_sites = code
                .prepared()
                .sites()
                .iter()
                .map(|site| site.site)
                .collect::<std::collections::BTreeSet<_>>();
            if let Some(issued_sites) = issued_sites {
                issued_sites
                    .validate_observations(code.sites.iter())
                    .map_err(SessionError::Compile)?;
                provenance
                    .native_sites
                    .merge(issued_sites)
                    .map_err(SessionError::Compile)?;
                selected_sites.extend(issued_sites.ids());
                for site in issued_sites.observations() {
                    if let Some(previous) = provenance.sites.get(&site.site) {
                        if !previous.same_metadata(site) {
                            return Err(ProgramProvenanceError::SiteMetadata(YieldSiteCollision {
                                site: site.site,
                                first: Box::new(previous.clone()),
                                second: Box::new(site.clone()),
                            })
                            .into());
                        }
                    } else {
                        provenance.sites.insert(site.site, site.clone());
                    }
                }
            } else {
                selected_sites.extend(
                    certification
                        .into_iter()
                        .flat_map(|certification| certification.groups.iter())
                        .flat_map(|group| group.group().definitions().sites())
                        .map(|site| site.site),
                );
            }
            for site in provenance.sites.values().filter(|site| {
                selected_sites.contains(&site.site)
                    && site.input_type_witnesses.len() == site.inputs.len()
                    && site.input_type_witnesses.iter().any(Option::is_some)
            }) {
                let witnesses = site
                    .input_type_witnesses
                    .iter()
                    .flatten()
                    .collect::<Vec<_>>();
                let signatures = site
                    .request_type_signatures
                    .iter()
                    .flat_map(|signatures| {
                        std::iter::once(signatures.reply()).chain(signatures.progress())
                    })
                    .collect::<Vec<_>>();
                let interfaces = original_source
                    .project_type_interfaces(&witnesses, &signatures)
                    .map_err(SessionError::Compile)?;
                let identity = interfaces.semantic_sha256();
                provenance
                    .authenticated_inputs
                    .insert(site.site, (Arc::new(interfaces), identity));
            }
        }
        Ok(provenance)
    }

    fn instantiate(&self, display_owners: &Arc<ActivationDisplayOwners>) -> Arc<ProgramProvenance> {
        let execution = self
            .execution_source
            .as_ref()
            .and_then(|source| match source {
                tidepool_toolchain::declaration_join::OriginalExecutionSource::Original(
                    evidence,
                ) => Some(Arc::new(OriginalExecutionContext {
                    evidence: evidence.clone(),
                    display_owners: display_owners.clone(),
                    displays: Mutex::default(),
                })),
                tidepool_toolchain::declaration_join::OriginalExecutionSource::PurePreview(_) => {
                    None
                }
            });
        Arc::new(ProgramProvenance {
            sites: self.sites.clone(),
            fresh_completion_sites: self.fresh_completion_sites.clone(),
            source_originals: self
                .source_originals
                .iter()
                .cloned()
                .map(Into::into)
                .collect(),
            native_sites: self.native_sites.clone(),
            original_sources: NativeSourceCustody::unknown(self.sites.keys().copied()),
            authenticated_inputs: self
                .authenticated_inputs
                .iter()
                .map(|(site, (types, identity))| {
                    (
                        *site,
                        AuthenticatedInputContext {
                            types: types.clone(),
                            type_identity: *identity,
                            execution: OriginalExecutionContexts::Unique(
                                execution
                                    .as_ref()
                                    .expect("authenticated input has execution custody")
                                    .clone(),
                            ),
                        },
                    )
                })
                .collect(),
        })
    }
}

#[derive(Clone, Debug)]
struct AuthenticatedInputContext {
    types: Arc<tidepool_toolchain::declaration_join::SelectedTypeInterfaces>,
    type_identity: [u8; 32],
    execution: OriginalExecutionContexts,
}

impl AuthenticatedInputContext {
    fn same_selected_acquisitions(&self, other: &Self) -> bool {
        self.type_identity == other.type_identity
            && self.types.same_authenticated_interfaces(&other.types)
            && self
                .execution
                .same_authenticated_execution(&other.execution)
    }

    #[cfg(test)]
    fn capture(
        types: Arc<tidepool_toolchain::declaration_join::SelectedTypeInterfaces>,
        execution: OriginalExecutionContexts,
    ) -> Self {
        Self {
            type_identity: types.semantic_sha256(),
            types,
            execution,
        }
    }
}

/// Compatible typed sites can travel through more than one original invocation.
/// Composition retains those scopes; only a consumer of original instance
/// visibility may demand a unique one.
#[derive(Clone, Debug)]
enum OriginalExecutionContexts {
    Unique(Arc<OriginalExecutionContext>),
    Ambiguous(BTreeMap<[u8; 32], Vec<Arc<OriginalExecutionContext>>>),
    Incomplete(BTreeMap<[u8; 32], Vec<Arc<OriginalExecutionContext>>>),
}

#[derive(Debug)]
struct OriginalExecutionContext {
    evidence: Arc<tidepool_toolchain::declaration_join::OriginalExecutionEvidence>,
    display_owners: Arc<ActivationDisplayOwners>,
    displays: Mutex<BTreeMap<[u8; 32], Vec<OriginalDisplayCapture>>>,
}

#[derive(Debug)]
struct OriginalDisplayCapture {
    prototype: Arc<tidepool_toolchain::checked_cell::ExactHostBindingPrototype>,
    owner: Arc<OriginalDisplayOwner>,
}

/// One run's weak index of compiler-issued display owners. Provenance and
/// mounted admissions retain owners; an index entry alone keeps no native code
/// alive. The owner's existing renderer slots remain the single-flight boundary.
#[derive(Debug, Default)]
pub struct ActivationDisplayOwners {
    owners: Mutex<OriginalDisplayIndex>,
}

#[derive(Debug, Default)]
struct OriginalDisplayIndex {
    buckets: BTreeMap<[u8; 32], Vec<Weak<OriginalDisplayOwner>>>,
    since_sweep: usize,
    next_sweep: usize,
}

impl OriginalDisplayIndex {
    fn prune_dead(&mut self) {
        self.since_sweep += 1;
        if self.since_sweep >= self.next_sweep.max(1) {
            self.buckets.retain(|_, bucket| {
                bucket.retain(|owner| owner.strong_count() != 0);
                !bucket.is_empty()
            });
            self.since_sweep = 0;
            // Snapshot the interval: an all-new-key stream must not move its
            // next sweep further away on every insertion.
            self.next_sweep = self.buckets.len().max(1);
        }
    }
}

impl ActivationDisplayOwners {
    fn intern(
        &self,
        display: Arc<tidepool_toolchain::activation_preview::OriginalDisplayContext>,
    ) -> Arc<OriginalDisplayOwner> {
        let mut owners = self.owners.lock();
        owners.prune_dead();
        let bucket = owners.buckets.entry(display.identity()).or_default();
        bucket.retain(|owner| owner.strong_count() != 0);
        for owner in bucket.iter().filter_map(Weak::upgrade) {
            if owner
                .display
                .as_ref()
                .is_some_and(|held| held.same_recorded_facts(&display))
            {
                return owner;
            }
        }
        let owner = Arc::new(OriginalDisplayOwner {
            identity: display.identity(),
            display: Some(display),
            renderers: Mutex::default(),
        });
        bucket.push(Arc::downgrade(&owner));
        owner
    }
}

#[derive(Debug)]
struct OriginalDisplayOwner {
    identity: [u8; 32],
    display: Option<Arc<tidepool_toolchain::activation_preview::OriginalDisplayContext>>,
    renderers: Mutex<
        BTreeMap<
            ActivationRendererKey,
            Arc<RendererSlot<SharedActivationRenderer, super::turn::ActivationRendererFailure>>,
        >,
    >,
}

impl OriginalExecutionContext {
    #[cfg(test)]
    fn capture(
        evidence: Arc<tidepool_toolchain::declaration_join::OriginalExecutionEvidence>,
    ) -> Arc<Self> {
        Arc::new(Self {
            evidence,
            display_owners: Arc::default(),
            displays: Mutex::default(),
        })
    }

    fn display_owner(
        &self,
        prototype: &Arc<tidepool_toolchain::checked_cell::ExactHostBindingPrototype>,
    ) -> Result<Arc<OriginalDisplayOwner>, crate::CompileError> {
        let witness = prototype
            .original_input_type()
            .expect("authenticated input");
        let mut displays = self.displays.lock();
        let bucket = displays.entry(prototype.digest()).or_default();
        for capture in bucket.iter() {
            if capture.prototype.producer() == prototype.producer()
                && capture
                    .prototype
                    .original_input_type()
                    .is_some_and(|original| original.original_bytes() == witness.original_bytes())
                && capture
                    .prototype
                    .type_interfaces()
                    .same_authenticated_interfaces(prototype.type_interfaces())
            {
                return Ok(capture.owner.clone());
            }
        }
        let owner = match self.evidence.completed() {
            Ok(complete) => self.display_owners.intern(
                tidepool_toolchain::activation_preview::OriginalDisplayContext::issue(
                    prototype, complete,
                )?,
            ),
            // Missing original evidence remains local to its exact provenance;
            // it cannot establish a shared negative instance observation.
            Err(_) => Arc::new(OriginalDisplayOwner {
                identity: self.evidence.identity(),
                display: None,
                renderers: Mutex::default(),
            }),
        };
        bucket.push(OriginalDisplayCapture {
            prototype: prototype.clone(),
            owner: owner.clone(),
        });
        Ok(owner)
    }
}

impl OriginalExecutionContext {
    fn same_authenticated_execution(&self, other: &Self) -> bool {
        self.evidence.same_authenticated_execution(&other.evidence)
    }
}

impl OriginalExecutionContexts {
    fn same_authenticated_execution(&self, other: &Self) -> bool {
        self.is_complete() == other.is_complete()
            && self.contexts().count() == other.contexts().count()
            && self.contexts().all(|context| {
                other
                    .contexts()
                    .any(|held| held.same_authenticated_execution(context))
            })
    }
}

impl OriginalExecutionContexts {
    fn contexts(&self) -> impl Iterator<Item = &Arc<OriginalExecutionContext>> {
        let (unique, ambiguous) = match self {
            Self::Unique(context) => (Some(context), None),
            Self::Ambiguous(contexts) | Self::Incomplete(contexts) => (None, Some(contexts)),
        };
        unique.into_iter().chain(
            ambiguous
                .into_iter()
                .flat_map(|contexts| contexts.values().flatten()),
        )
    }

    fn is_complete(&self) -> bool {
        !matches!(self, Self::Incomplete(_))
    }

    fn mark_incomplete(&mut self) {
        let contexts = match self {
            Self::Unique(context) => {
                BTreeMap::from([(context.evidence.identity(), vec![context.clone()])])
            }
            Self::Ambiguous(contexts) => std::mem::take(contexts),
            Self::Incomplete(_) => return,
        };
        *self = Self::Incomplete(contexts);
    }

    fn require_complete(&self, site: u64) -> Result<(), ResidentError> {
        if self.is_complete() {
            Ok(())
        } else {
            Err(ResidentError::UnauthenticatedActivationInputWitness { site })
        }
    }

    fn merge(&mut self, other: &Self) {
        if !other.is_complete() {
            self.mark_incomplete();
        }
        for context in other.contexts() {
            match self {
                Self::Unique(previous) if previous.same_authenticated_execution(context) => {}
                Self::Unique(previous) => {
                    let mut contexts = BTreeMap::<_, Vec<_>>::new();
                    contexts
                        .entry(previous.evidence.identity())
                        .or_default()
                        .push(previous.clone());
                    contexts
                        .entry(context.evidence.identity())
                        .or_default()
                        .push(context.clone());
                    *self = Self::Ambiguous(contexts);
                }
                Self::Ambiguous(contexts) | Self::Incomplete(contexts) => {
                    let bucket = contexts.entry(context.evidence.identity()).or_default();
                    if !bucket
                        .iter()
                        .any(|held| held.same_authenticated_execution(context))
                    {
                        bucket.push(context.clone());
                    }
                }
            }
        }
    }

    fn require_unique(&self, site: u64) -> Result<Arc<OriginalExecutionContext>, ResidentError> {
        match self {
            Self::Unique(context) => Ok(Arc::clone(context)),
            Self::Incomplete(_) => {
                Err(ResidentError::UnauthenticatedActivationInputWitness { site })
            }
            Self::Ambiguous(contexts) => {
                Err(ResidentError::AmbiguousActivationInputOriginalContext {
                    site,
                    contexts: contexts
                        .values()
                        .flatten()
                        .map(|context| context.evidence.identity())
                        .collect(),
                })
            }
        }
    }
}

/// Detached native value with its original immutable compiler provenance.
/// Only this session's custody exporter can pair the two; importing never
/// manufactures compiler observations or authenticated input authority.
#[must_use = "a resident parcel must be imported or deliberately dropped"]
pub struct ResidentParcel {
    native: Parcel,
    provenance: Arc<ProgramProvenance>,
}

static_assertions::assert_not_impl_any!(ResidentParcel: Clone, Copy);

impl ResidentParcel {
    pub fn bytes(&self) -> usize {
        self.native.bytes()
    }
}

#[derive(Clone, Debug, thiserror::Error, PartialEq, Eq)]
pub enum ProgramProvenanceError {
    #[error(transparent)]
    SiteMetadata(#[from] YieldSiteCollision),
    #[error("native site authority conflict: {0}")]
    NativeSiteAuthority(String),
    #[error("typed input authority conflict at site {site}: {existing:?} != {incoming:?}")]
    AuthenticatedInputTypeContext {
        site: u64,
        existing: [u8; 32],
        incoming: [u8; 32],
    },
}

#[derive(Clone, Copy)]
enum ProvenanceMerge {
    MetadataOnly,
    WithRuntimeSources,
}

impl ProgramProvenance {
    pub fn same_selected_acquisitions(&self, other: &Self) -> bool {
        self.sites == other.sites
            && self.fresh_completion_sites == other.fresh_completion_sites
            && self.source_originals.len() == other.source_originals.len()
            && self
                .source_originals
                .iter()
                .zip(&other.source_originals)
                .all(|(left, right)| left.same_custody(right))
            && self
                .native_sites
                .same_selected_acquisitions(&other.native_sites)
            && self.authenticated_inputs.len() == other.authenticated_inputs.len()
            && self.authenticated_inputs.iter().all(|(site, input)| {
                other
                    .authenticated_inputs
                    .get(site)
                    .is_some_and(|held| input.same_selected_acquisitions(held))
            })
            && self
                .original_sources
                .same_selected_acquisitions(&other.original_sources)
    }

    pub fn from_sites(sites: &[YieldSite]) -> Result<Self, ProgramProvenanceError> {
        let mut provenance = Self::default();
        provenance.extend(sites)?;
        Ok(provenance)
    }

    fn extend(&mut self, sites: &[YieldSite]) -> Result<(), ProgramProvenanceError> {
        let mut completed = Vec::with_capacity(sites.len());
        for site in sites {
            if let Some(previous) = self.sites.get(&site.site) {
                if !previous.same_metadata(site) {
                    self.original_sources.complete_keys(completed);
                    return Err(YieldSiteCollision {
                        site: site.site,
                        first: Box::new(previous.clone()),
                        second: Box::new(site.clone()),
                    }
                    .into());
                }
            } else {
                self.sites.insert(site.site, site.clone());
            }
            completed.push(site.site);
        }
        self.original_sources.complete_keys(completed);
        Ok(())
    }

    pub(super) fn source_custody(&self) -> NativeSourceCustody {
        let mut sources = self.original_sources.clone();
        sources.complete_keys(self.sites.keys().copied().chain(self.native_sites.ids()));
        sources
    }

    fn merge(&mut self, other: &Self) -> Result<(), ProgramProvenanceError> {
        self.merge_with(other, ProvenanceMerge::WithRuntimeSources)
    }

    fn merge_metadata(&mut self, other: &Self) -> Result<(), ProgramProvenanceError> {
        self.merge_with(other, ProvenanceMerge::MetadataOnly)
    }

    fn merge_with(
        &mut self,
        other: &Self,
        mode: ProvenanceMerge,
    ) -> Result<(), ProgramProvenanceError> {
        // A failed composition leaves the original value's evidence unchanged.
        // Site/type compatibility is independent of original execution scope.
        let mut native_sites = self.native_sites.clone();
        native_sites
            .merge(&other.native_sites)
            .map_err(|error| ProgramProvenanceError::NativeSiteAuthority(error.to_string()))?;
        native_sites
            .validate_observations(self.sites.values())
            .map_err(|error| ProgramProvenanceError::NativeSiteAuthority(error.to_string()))?;
        native_sites
            .validate_observations(other.sites.values())
            .map_err(|error| ProgramProvenanceError::NativeSiteAuthority(error.to_string()))?;
        for site in other.sites.values() {
            if let Some(previous) = self.sites.get(&site.site) {
                if !previous.same_metadata(site) {
                    return Err(YieldSiteCollision {
                        site: site.site,
                        first: Box::new(previous.clone()),
                        second: Box::new(site.clone()),
                    }
                    .into());
                }
            }
        }
        for (site, interfaces) in &other.authenticated_inputs {
            if self.authenticated_inputs.get(site).is_some_and(|previous| {
                previous.type_identity != interfaces.type_identity
                    || !previous
                        .types
                        .same_authenticated_interfaces(&interfaces.types)
            }) {
                return Err(ProgramProvenanceError::AuthenticatedInputTypeContext {
                    site: *site,
                    existing: self.authenticated_inputs[site].type_identity,
                    incoming: interfaces.type_identity,
                });
            }
        }
        // Each participating output must carry its own typed authentication.
        // Missing sites are neutral; missing proof for a present site cannot be
        // repaired by merging a different output's context. Retain known
        // contexts so later compositions still check all conflicting evidence.
        let incomplete_inputs: std::collections::BTreeSet<_> = [self as &Self, other]
            .into_iter()
            .flat_map(|provenance| {
                provenance
                    .sites
                    .keys()
                    .copied()
                    .chain(provenance.native_sites.ids())
                    .filter(|site| !provenance.authenticated_inputs.contains_key(site))
            })
            .collect();
        if matches!(mode, ProvenanceMerge::WithRuntimeSources) {
            // Missing metadata evidence becomes Unknown at this owner boundary,
            // after checking each operand's complete root rather than its leaves.
            self.original_sources.complete_keys(
                other
                    .sites
                    .keys()
                    .filter(|site| self.sites.contains_key(site))
                    .copied(),
            );
            let mut incoming = other.original_sources.clone();
            incoming.complete_keys(other.sites.keys().copied());
            self.original_sources.merge(&incoming);
        }
        for site in other.sites.values() {
            self.sites.entry(site.site).or_insert_with(|| site.clone());
        }
        for (site, interfaces) in &other.authenticated_inputs {
            self.authenticated_inputs
                .entry(*site)
                .and_modify(|previous| previous.execution.merge(&interfaces.execution))
                .or_insert_with(|| interfaces.clone());
        }
        for site in incomplete_inputs {
            if let Some(interfaces) = self.authenticated_inputs.get_mut(&site) {
                interfaces.execution.mark_incomplete();
            }
        }
        for source in &other.source_originals {
            if !self
                .source_originals
                .iter()
                .any(|held| held.same_custody(source))
            {
                self.source_originals.push(source.clone());
            }
        }
        self.native_sites = native_sites;
        self.fresh_completion_sites
            .extend(other.fresh_completion_sites.iter().copied());
        Ok(())
    }

    /// Completion authority follows the requesting code's issued sites,
    /// including its selected retained native dependencies.
    #[must_use]
    pub fn has_completion_site(&self, site: u64) -> bool {
        self.native_sites.has_completion_site(site) || self.fresh_completion_sites.contains(&site)
    }

    /// Observe exact issued completion authority without promoting site metadata.
    #[must_use]
    pub fn completion_site_ids(&self) -> std::collections::BTreeSet<u64> {
        self.fresh_completion_sites
            .iter()
            .copied()
            .chain(
                self.native_sites
                    .ids()
                    .filter(|site| self.native_sites.has_completion_site(*site)),
            )
            .collect()
    }

    #[must_use]
    pub fn site(&self, site: u64) -> Option<&YieldSite> {
        self.sites.get(&site)
    }

    #[must_use]
    pub fn sites(&self) -> Vec<YieldSite> {
        self.sites.values().cloned().collect()
    }
}

use tidepool_codegen::scope::ScopeId;
use tidepool_repr::PrincipalId;

use super::persistent::{PersistentSession, ScopeRetirement};
use super::turn::{BoundBinder, HostBindingAuthority, ValueTier};
use super::OutputSink;
use super::{SessionError, SessionLib, SourceImports};

/// Runtime context applied to every entry into a resident session.
///
/// These fields describe one logical execution window: `resource_scope`
/// owns parked frames and live handles, while `lexical_scope` selects the
/// declarations and bindings visible to compilation, and `principal` names
/// the exact runtime authority used by effect handlers. Keeping them in one
/// value prevents a shared session from combining one caller's heap ownership,
/// lexical environment, and privileges with another caller's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionRunContext {
    pub resource_scope: RealmId,
    pub lexical_scope: ScopeId,
    pub principal: PrincipalId,
}

/// A compiler-issued host mount must have this exact outer nominal type. The
/// unit is authenticated by [`BoundBinder::host_authority`]; module and type
/// constructor identify the shipped surface the host builder knows how to
/// construct.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HostBindingType {
    authority: HostBindingAuthority,
    module: &'static str,
    name: &'static str,
}

impl HostBindingType {
    pub(super) fn frame_authorization(self, frame: &mut impl FnMut(&[u8])) {
        frame(self.module.as_bytes());
        frame(self.name.as_bytes());
    }
    pub const JSON_VALUE: Self = Self {
        authority: HostBindingAuthority::JsonValue,
        module: "Tidepool.Aeson.Value",
        name: "Value",
    };
    pub const TEXT: Self = Self {
        authority: HostBindingAuthority::Text,
        module: "Data.Text.Internal",
        name: "Text",
    };
}

/// Complete representation evidence needed by one fixed host builder.
#[derive(Clone, Copy, Debug)]
enum HostRepresentation {
    Json(JsonLayout<DataConId>),
    Text { text: DataConId },
}

impl HostRepresentation {
    fn host_type(self) -> HostBindingType {
        match self {
            Self::Json(_) => HostBindingType::JSON_VALUE,
            Self::Text { .. } => HostBindingType::TEXT,
        }
    }

    fn matches_payload(self, payload: &HostPayload<'_>) -> bool {
        matches!(
            (self, payload),
            (Self::Json(_), HostPayload::Json(_)) | (Self::Text { .. }, HostPayload::Text(_))
        )
    }

    fn build(
        self,
        engine: &mut super::prepared::PreparedEngine,
        realm: RealmId,
        payload: HostPayload<'_>,
    ) -> Result<PreparedHandle, PreparedRuntimeError> {
        match (self, payload) {
            (Self::Json(layout), HostPayload::Json(value)) => {
                engine.build_host_json(realm, value, &layout)
            }
            (Self::Text { text }, HostPayload::Text(value)) => {
                engine.build_host_text_exact(realm, value, text)
            }
            _ => Err(PreparedRuntimeError::HostMount {
                detail: "host payload differs from its authenticated carrier".into(),
            }),
        }
    }
}

#[derive(Debug)]
struct HostCarrierShape {
    tier: ValueTier,
    type_display: String,
    root: TypeIdentity,
}

enum HostCarrierOrigin {
    Reusable(HostCarrierShape),
    Checked {
        request: CheckedImageRequest,
        admission: Arc<super::RuntimeCheckedItemAdmission>,
        binder: BoundBinder,
        type_owner: Arc<tidepool_toolchain::checked_cell::ExactHostBindingPrototype>,
    },
    Interface {
        admission: Arc<super::RuntimeHostBindingAdmission>,
        binder: BoundBinder,
        proof: Arc<tidepool_toolchain::checked_cell::ExactHostBindingInterface>,
    },
}

#[derive(Clone, Copy)]
enum HostBindingReservation<'a> {
    Interface(&'a super::RuntimeBindingInterfaceReservation),
    Carrier(&'a super::RuntimeCheckedItemAdmission),
}

impl HostBindingReservation<'_> {
    fn validate_target(
        &self,
        state: &PersistentSession,
        scope: ScopeId,
        binding: &str,
    ) -> Result<(), SessionError> {
        match self {
            Self::Interface(reservation) => state.validate_binding_interface_target(reservation),
            Self::Carrier(_) => state.validate_fresh_host_binding_in(scope, binding),
        }
    }

    fn matches(self, scope: ScopeId, generation: Generation, binder: &BoundBinder) -> bool {
        match self {
            Self::Interface(reservation) => {
                reservation.scope == scope
                    && reservation.generation() == generation
                    && reservation.binding() == binder.name
            }
            Self::Carrier(admission) => {
                admission.prefix().admission().lexical_scope() == scope
                    && admission.generation() == Some(generation)
                    && admission
                        .prefix()
                        .admission()
                        .host_carrier()
                        .is_some_and(|(binding, _)| binding == binder.name)
            }
        }
    }
}

struct HostBindingInstall<'a> {
    reservation: HostBindingReservation<'a>,
    interface: super::persistent::StagedCheckedValueInterface,
    private_input: Option<PrivateHostBinding<'a>>,
}

#[derive(Clone, Copy)]
enum PrivateHostBinding<'a> {
    Hidden(&'a Arc<super::PrivateExecutionAdmission>),
    Visible(&'a Arc<super::PrivateExecutionAdmission>),
}

/// Registration owns only the pre-mount reservation. The committed receipt
/// takes over before this guard can release a physically mounted binding.
struct PendingActivationMount {
    execution: Arc<super::PrivateExecutionAdmission>,
    binding: SessionVarId,
    mounted: bool,
}

impl Drop for PendingActivationMount {
    fn drop(&mut self) {
        if !self.mounted {
            let _ = self
                .execution
                .settle_pending_host(self.binding, super::admission::PendingHostKind::Visible);
        }
    }
}

impl<'a> PrivateHostBinding<'a> {
    fn admission(self) -> &'a Arc<super::PrivateExecutionAdmission> {
        match self {
            Self::Hidden(admission) | Self::Visible(admission) => admission,
        }
    }

    fn is_hidden(self) -> bool {
        matches!(self, Self::Hidden(_))
    }
}

enum PreparedBindingInstall<'a> {
    Turn(ProgramId),
    CheckedTurn(&'a CheckedTurnCompletion),
    Host(HostBindingInstall<'a>),
}

enum HostBindingCapture {
    Ordinary,
    Private(super::persistent::PrivateHostBindingCommit),
}

impl HostBindingCapture {
    fn require_ordinary(self) -> Result<(), ResidentError> {
        match self {
            Self::Ordinary => Ok(()),
            Self::Private(_) => Err(ResidentError::UnsupportedCheckedTurn),
        }
    }
}

enum PreparedBindingCapture {
    Ordinary,
    Checked(CapturedCheckedValues),
    Host(HostBindingCapture),
}

impl PreparedBindingCapture {
    fn into_checked(self) -> Result<Option<CapturedCheckedValues>, ResidentError> {
        match self {
            Self::Ordinary => Ok(None),
            Self::Checked(values) => Ok(Some(values)),
            Self::Host(_) => Err(ResidentError::UnsupportedCheckedTurn),
        }
    }

    fn into_host(self) -> Result<HostBindingCapture, ResidentError> {
        match self {
            Self::Ordinary => Ok(HostBindingCapture::Ordinary),
            Self::Host(capture) => Ok(capture),
            Self::Checked(_) => Err(ResidentError::UnsupportedCheckedTurn),
        }
    }
}

/// Fixed host representation and native type evidence retained with the
/// original checked source owner. This grants no fresh binding by itself.
pub struct HostBindingPrototype {
    request: CheckedImageRequest,
    compiler: Arc<tidepool_toolchain::checked_cell::ExactHostBindingPrototype>,
    code: Arc<TurnCode<'static>>,
    representation: HostRepresentation,
    authority_digest: [u8; 32],
    _source_owner: super::admission::RuntimeHostPrototypeSource,
}

impl HostBindingPrototype {
    pub fn compiler(&self) -> &Arc<tidepool_toolchain::checked_cell::ExactHostBindingPrototype> {
        &self.compiler
    }
    pub fn authority_digest(&self) -> [u8; 32] {
        self.authority_digest
    }
}

/// Complete representation for one fixed host builder. Checked carriers retain
/// their original reservation; interface instances retain a fresh sealed host
/// admission. Reusable carriers provide only generic embedding authority.
pub struct HostCarrier {
    code: Arc<TurnCode<'static>>,
    representation: HostRepresentation,
    origin: HostCarrierOrigin,
}

/// An original carrier paired with the images for its exact installation
/// mode. It still needs its live reservation, source scope and payload checks.
pub struct PreparedHostCarrier {
    carrier: HostCarrier,
    images: CheckedItemImages,
}

impl std::ops::Deref for PreparedHostCarrier {
    type Target = HostCarrier;

    fn deref(&self) -> &HostCarrier {
        &self.carrier
    }
}

impl HostCarrier {
    /// Copy only immutable input into the image task. Reservations and source
    /// custody remain with this carrier until installation or cancellation.
    pub fn image_request(&self) -> Result<CheckedImageRequest, ResidentError> {
        match &self.origin {
            HostCarrierOrigin::Checked { request, .. } => Ok(request.clone()),
            HostCarrierOrigin::Interface { admission, .. } => {
                Ok(admission.prototype.request.clone())
            }
            HostCarrierOrigin::Reusable(_) => Err(ResidentError::UnsupportedCheckedTurn),
        }
    }

    pub fn with_images(
        self,
        images: CheckedItemImages,
    ) -> Result<PreparedHostCarrier, ResidentError> {
        images.0.native_plan(&self.code())?;
        Ok(PreparedHostCarrier {
            carrier: self,
            images,
        })
    }

    /// Validate a reusable representation from the generic embedding caller's
    /// code. This supplies no checked authority: a checked compilation cannot
    /// be converted into a fresh-name mount or stripped of its reservation.
    pub fn from_compiled(
        binder: &BoundBinder,
        code: TurnCode<'_>,
        host_type: HostBindingType,
    ) -> Result<Self, ResidentError> {
        refuse_checked_turn(&code)?;
        let (root, representation) = host_representation(binder, &code, host_type)?;
        Ok(Self {
            code: Arc::new(code.into_owned()),
            representation,
            origin: HostCarrierOrigin::Reusable(HostCarrierShape {
                tier: binder.tier,
                type_display: binder.type_display.clone(),
                root,
            }),
        })
    }

    /// Bind complete representation evidence to the original checked item.
    pub fn from_checked(
        admission: Arc<super::RuntimeCheckedItemAdmission>,
        binder: BoundBinder,
        code: TurnCode<'_>,
        expected: HostBindingType,
        step: CheckedStep,
    ) -> Result<Self, ResidentError> {
        let CheckedStep::Executable(request) = step else {
            return Err(ResidentError::UnsupportedCheckedTurn);
        };
        if !request.is_checked_for(&code) {
            return Err(ResidentError::UnsupportedCheckedTurn);
        }
        let generation = admission.value_generation()?;
        if admission.prefix().admission().host_carrier() != Some((binder.name.as_str(), expected))
            || binder.module != SessionModule::val(generation).module_name()
            || !code.sites.is_empty()
        {
            return Err(ResidentError::UnsupportedCheckedTurn);
        }
        let certification = code
            .certification
            .as_ref()
            .as_ref()
            .ok_or(ResidentError::UnsupportedCheckedTurn)?;
        let execution = certification
            .checked_execution()
            .ok_or(ResidentError::UnsupportedCheckedTurn)?;
        if certification
            .checked_prefix()
            .is_none_or(|prefix| !Arc::ptr_eq(prefix, admission.prefix()))
            || execution.item() != admission.item()
        {
            return Err(ResidentError::UnsupportedCheckedTurn);
        }
        certification
            .validate_checked_table(code.table())
            .map_err(SessionError::Compile)?;
        certification
            .validate_checked_bind(
                code.prepared(),
                Some(generation.0),
                std::slice::from_ref(&binder),
            )
            .map_err(SessionError::Compile)?;
        let interface = execution
            .value_interface_certificate()
            .ok_or(ResidentError::UnsupportedCheckedTurn)?;
        if interface.owner() != SessionModule::val(generation) {
            return Err(ResidentError::UnsupportedCheckedTurn);
        }
        let (_, representation) = host_representation(&binder, &code, expected)?;
        let type_owner =
            tidepool_toolchain::checked_cell::ExactHostBindingPrototype::from_checked(execution)
                .map_err(SessionError::Compile)?;
        Ok(Self {
            code: Arc::new(code.into_owned()),
            representation,
            origin: HostCarrierOrigin::Checked {
                request,
                admission,
                binder,
                type_owner,
            },
        })
    }

    /// Original checked ownership; no caller can substitute another binder.
    pub fn checked_binding(
        &self,
    ) -> Result<(&Arc<super::RuntimeCheckedItemAdmission>, &BoundBinder), ResidentError> {
        match &self.origin {
            HostCarrierOrigin::Checked {
                admission, binder, ..
            } => Ok((admission, binder)),
            HostCarrierOrigin::Reusable(_) | HostCarrierOrigin::Interface { .. } => {
                Err(ResidentError::UnsupportedCheckedTurn)
            }
        }
    }

    /// Preserve the original compiler-issued binding across both checked host
    /// admission forms. Reusable generic embeddings have no such authority.
    pub fn binding(&self) -> Result<&BoundBinder, ResidentError> {
        match &self.origin {
            HostCarrierOrigin::Checked { binder, .. }
            | HostCarrierOrigin::Interface { binder, .. } => Ok(binder),
            HostCarrierOrigin::Reusable(_) => Err(ResidentError::UnsupportedCheckedTurn),
        }
    }

    fn type_owner(
        &self,
    ) -> Result<&Arc<tidepool_toolchain::checked_cell::ExactHostBindingPrototype>, ResidentError>
    {
        match &self.origin {
            HostCarrierOrigin::Checked { type_owner, .. } => Ok(type_owner),
            HostCarrierOrigin::Interface { proof, .. } => Ok(proof.prototype()),
            HostCarrierOrigin::Reusable(_) => Err(ResidentError::UnsupportedCheckedTurn),
        }
    }

    /// Borrow the native type already retained by this exact checked carrier.
    /// Generic representation-only embeddings do not supply this witness.
    pub fn type_signature(
        &self,
    ) -> Result<&tidepool_toolchain::checked_cell::ExactCheckedSignature, ResidentError> {
        Ok(self.type_owner()?.signature())
    }

    /// Retain the selected original TYPE interfaces, without execution custody.
    pub fn type_interfaces(
        &self,
    ) -> Result<&Arc<tidepool_toolchain::declaration_join::SelectedTypeInterfaces>, ResidentError>
    {
        Ok(self.type_owner()?.type_interfaces())
    }

    pub fn session_root(&self) -> Result<&Path, ResidentError> {
        match &self.origin {
            HostCarrierOrigin::Checked { admission, .. } => Ok(admission.snapshot().session_root()),
            HostCarrierOrigin::Interface { admission, .. } => Ok(&admission.session_root),
            HostCarrierOrigin::Reusable(_) => Err(ResidentError::UnsupportedCheckedTurn),
        }
    }

    /// Authenticate one fresh compiler interface against its runtime reservation
    /// and reusable original representation. No authored recipe is fabricated.
    pub fn from_interface(
        admission: Arc<super::RuntimeHostBindingAdmission>,
        proof: Arc<tidepool_toolchain::checked_cell::ExactHostBindingInterface>,
    ) -> Result<Self, ResidentError> {
        let binder =
            super::turn::decode_bound_binder(proof.binder()).map_err(SessionError::Compile)?;
        if !Arc::ptr_eq(proof.prototype(), admission.prototype.compiler())
            || proof.admission_digest() != admission.digest()
            || proof.generation() != admission.generation().0
            || binder.name != admission.binding()
            || binder.module != SessionModule::val(admission.generation()).module_name()
            || binder.var_id != session_var_id(&binder.module, &binder.name)
            || proof.value_interface_certificate().owner()
                != SessionModule::val(admission.generation())
        {
            return Err(ResidentError::UnsupportedCheckedTurn);
        }
        let prototype = &admission.prototype;
        let (_, representation) = host_representation(
            &binder,
            &prototype.code.borrowed(),
            prototype.representation.host_type(),
        )?;
        Ok(Self {
            code: prototype.code.clone(),
            representation,
            origin: HostCarrierOrigin::Interface {
                admission,
                binder,
                proof,
            },
        })
    }

    /// Borrow the immutable compiler proof without changing carrier ownership.
    pub fn code(&self) -> TurnCode<'_> {
        self.code.borrowed()
    }

    /// The hand-written source stub a mount under `module_name`/`binder_name`
    /// writes at `<session_root>/<relative_hs_path>` — an ordinary home
    /// module GHC's downsweep finds on the session include path, never
    /// passed as `--inject-val` (it has no `.hi`). Its self-referential
    /// `NOINLINE` body is never evaluated: only the binder's `Name` (and
    /// through it, its `stableVarId`) is real; the persistent binding store
    /// supplies the actual value at link time.
    ///
    /// The `GHC.Magic.lazy` wrapper is load-bearing, not cosmetic. The
    /// session pipeline compiles every home module (this stub included) at
    /// `OptimizeEveryModule`, and a bare self-reference `x = x` at that tier
    /// gets a bottoming strictness signature from GHC's demand analysis (it
    /// provably loops if forced). A reference turn compiled in the same
    /// multi-module session sees that signature -- no cross-module
    /// unfolding needed for it, a signature alone drives case-of-bottom --
    /// and simplifies a later `case binder_name of { Con ... }` down to
    /// just `binder_name`, dropping every alternative; at runtime
    /// `binder_name` resolves to the real, non-bottoming retained value and
    /// the dropped case has nothing to dispatch to (a JIT `CaseMiss`).
    /// `OPTIONS_GHC -fomit-interface-pragmas` on the stub does NOT fix this:
    /// `canonicalizeDFlags`'s unconditional `updOptLevel 2` (re-applied per
    /// module, `GhcPipeline.hs`) resets `Opt_OmitInterfacePragmas` back to
    /// its `-O2` default regardless of a per-module pragma requesting
    /// otherwise. `GHC.Magic.lazy` instead defeats the *inference itself*:
    /// it is a standard, safe (no `unsafeCoerce`) library primitive whose
    /// specific purpose is to make demand analysis not see through an
    /// expression, so `x = lazy x` never earns a bottoming signature to
    /// begin with, regardless of optimization tier.
    fn stub_source(&self, module_name: &str, binder_name: &str) -> String {
        format!(
            "module {module_name} ({binder_name}) where\n\
             import qualified {ty_module} as TidepoolCarrierType\n\
             import qualified GHC.Magic as TidepoolCarrierMagic\n\
             {{-# NOINLINE {binder_name} #-}}\n\
             {binder_name} :: TidepoolCarrierType.{ty_name}\n\
             {binder_name} = TidepoolCarrierMagic.lazy {binder_name}\n",
            ty_module = self.representation.host_type().module,
            ty_name = self.representation.host_type().name,
        )
    }
}

/// Fixed host values accepted by a [`HostCarrier`].
pub enum HostPayload<'a> {
    Json(&'a serde_json::Value),
    Text(&'a str),
}

fn json_runtime_layout_optional(prepared: &PreparedProgram) -> Option<JsonLayout<DataConId>> {
    prepared.json_layout().and_then(|layout| {
        let constructors = prepared.constructors();
        (*layout)
            .try_map(|constructor| {
                constructors
                    .get(constructor.0 as usize)
                    .map(|row| row.host_id)
                    .ok_or(())
            })
            .ok()
    })
}

fn json_runtime_layout(prepared: &PreparedProgram) -> Result<JsonLayout<DataConId>, ResidentError> {
    json_runtime_layout_optional(prepared).ok_or_else(|| {
        ResidentError::Run(RuntimeError::Jit(EffectError::Handler(
            "compiled host mount has no authenticated JSON layout".into(),
        )))
    })
}

fn host_mount_failure(detail: impl Into<String>) -> ResidentError {
    ResidentError::Run(RuntimeError::Jit(EffectError::Handler(detail.into())))
}

fn exact_host_constructor(
    code: &TurnCode<'_>,
    root: &TypeIdentity,
    occurrence: &str,
    fields: &[RuntimeRep],
) -> Result<DataConId, ResidentError> {
    let mut rows = code.prepared().constructors().iter().filter(|row| {
        row.identity.family == *root
            && row.identity.symbol.unit == root.symbol.unit
            && row.identity.symbol.module == root.symbol.module
            && row.identity.symbol.namespace == "constructor"
            && row.identity.symbol.occurrence == occurrence
            && row.identity.symbol.record_parent.is_none()
    });
    let row = rows.next().ok_or_else(|| {
        host_mount_failure(format!(
            "host mount lacks exact constructor {}:{}:{occurrence}",
            root.symbol.unit, root.symbol.module
        ))
    })?;
    if rows.any(|other| other != row)
        || row.result_rep != RuntimeRep::LiftedRef
        || row.field_reps != fields
        || row.tag != 1
        || row.family_size != 1
        || code
            .table()
            .validate_constructors(std::slice::from_ref(row))
            .is_err()
    {
        return Err(host_mount_failure(
            "host constructor differs from its authenticated table",
        ));
    }
    Ok(row.host_id)
}

fn host_representation(
    binder: &BoundBinder,
    code: &TurnCode<'_>,
    expected: HostBindingType,
) -> Result<(TypeIdentity, HostRepresentation), ResidentError> {
    require_host_binding_authority(binder, expected)?;
    let root = binder
        .root_head
        .as_ref()
        .ok_or_else(|| host_mount_failure("compiled host binder lacks its nominal root"))?;
    if root.symbol.unit.is_empty()
        || root.symbol.module != expected.module
        || root.symbol.occurrence != expected.name
        || root.symbol.namespace != "type"
        || root.symbol.record_parent.is_some()
    {
        return Err(host_mount_failure(
            "compiled host binder differs from its authenticated nominal root",
        ));
    }
    let representation = match expected.authority {
        HostBindingAuthority::JsonValue => {
            let layout = json_runtime_layout(code.prepared())?;
            let constructors = code.prepared().constructors();
            (*code
                .prepared()
                .json_layout()
                .ok_or_else(|| host_mount_failure("host JSON layout missing"))?)
            .try_map(|id| {
                let row = constructors
                    .get(id.0 as usize)
                    .ok_or_else(|| host_mount_failure("host JSON layout constructor missing"))?;
                if code
                    .table()
                    .validate_constructors(std::slice::from_ref(row))
                    .is_err()
                {
                    return Err(host_mount_failure(
                        "host JSON layout differs from its compiler table",
                    ));
                }
                Ok(())
            })?;
            for id in [
                layout.object,
                layout.array,
                layout.string,
                layout.number,
                layout.bool_,
                layout.null,
            ] {
                if constructors
                    .iter()
                    .find(|row| row.host_id == id)
                    .is_none_or(|row| row.identity.family != *root)
                {
                    return Err(host_mount_failure(
                        "host JSON layout disagrees with its original nominal root",
                    ));
                }
            }
            HostRepresentation::Json(layout)
        }
        HostBindingAuthority::Text => HostRepresentation::Text {
            text: exact_host_constructor(
                code,
                root,
                "Text",
                &[
                    RuntimeRep::UnliftedRef,
                    RuntimeRep::Int(64),
                    RuntimeRep::Int(64),
                ],
            )?,
        },
    };
    Ok((root.clone(), representation))
}

/// Require the compiler-issued sidecar before any host mount can merge a
/// constructor table or install its carrier program. A same-spelling type from
/// another unit has no sidecar, because the extractor compares its exact GHC
/// module identity while minting this tag.
fn require_host_binding_authority(
    binder: &BoundBinder,
    expected: HostBindingType,
) -> Result<(), ResidentError> {
    if binder.host_authority == Some(expected.authority) {
        return Ok(());
    }
    Err(ResidentError::Run(RuntimeError::Jit(EffectError::Handler(
        format!(
            "compiled binder `{}` has host authority {:?}; host mount requires {:?}",
            binder.name, binder.host_authority, expected.authority,
        ),
    ))))
}

impl SessionRunContext {
    pub const ROOT: Self = Self {
        resource_scope: RealmId::ROOT,
        lexical_scope: ScopeId::ROOT,
        principal: PrincipalId::SYSTEM,
    };

    #[must_use]
    pub const fn new(
        resource_scope: RealmId,
        lexical_scope: ScopeId,
        principal: PrincipalId,
    ) -> Self {
        Self {
            resource_scope,
            lexical_scope,
            principal,
        }
    }
}

impl Default for SessionRunContext {
    fn default() -> Self {
        Self::ROOT
    }
}

/// Exclusive owned handle for one machine-rooted value.
///
/// The session creates this handle when a finalized value leaves a parked frame
/// or when a caller explicitly retains independent custody of a live binding.
/// Consuming operations may deliver it once, adopt it into a binding, move it
/// to another resource scope, or discard it. Raw [`ValueHandle`] access stays
/// inside this module, so external callers cannot duplicate an ownership
/// token through a numeric ID. Dropping the handle queues its root for release
/// at the next mutable entry into its originating session; resource-scope or
/// machine teardown remains the final cleanup backstop if the session is
/// never entered again.
///
#[must_use = "custody must be delivered, mounted, retained, or deliberately discarded"]
#[derive(Debug)]
pub struct RootCustody {
    handle: Option<ValueHandle>,
    provenance: Arc<ProgramProvenance>,
    child_borrow: Option<ChildCallbackCustody>,
    // Native release-producing fields must drop before the final custody notification.
    cleanup: CustodyLease,
}

// Custody must remain exclusive.
static_assertions::assert_not_impl_any!(RootCustody: Clone, Copy);

/// Live receiver code captured from one authenticated parked registration.
/// Only its originating session can execute it, in the captured resource scope.
#[must_use = "request receiver entry must be run or deliberately dropped"]
#[derive(Debug)]
pub struct RequestReceiverEntry {
    custody: RootCustody,
    realm: RealmId,
}

static_assertions::assert_not_impl_any!(RequestReceiverEntry: Clone, Copy);

/// The original live activation input and its compiler-issued request type.
/// It is captured from one parked request boundary, never assembled from an
/// arbitrary type string and an unrelated value handle.
#[derive(Debug)]
pub struct RuntimeActivationInput {
    original_source: Arc<super::RuntimeOriginalSource>,
    site: u64,
    input_type: String,
    type_evidence: Arc<super::prepared::SiteTypeEvidence>,
    input_type_witness: Arc<tidepool_toolchain::checked_cell::CanonicalInputTypeWitness>,
    prototype: Arc<tidepool_toolchain::checked_cell::ExactHostBindingPrototype>,
    original_execution: Arc<tidepool_toolchain::declaration_join::OriginalExecutionEvidence>,
    renderer_owner: Arc<OriginalDisplayOwner>,
    progress_type_witness: Option<Arc<tidepool_toolchain::checked_cell::CanonicalInputTypeWitness>>,
    // Retain machine custody through source and renderer release.
    custody: RootCustody,
}

static_assertions::assert_not_impl_any!(RuntimeActivationInput: Clone, Copy);

impl RuntimeActivationInput {
    pub fn original_source(&self) -> Arc<super::RuntimeOriginalSource> {
        self.original_source.clone()
    }

    /// The binding issued by the original activation-input admission.
    pub fn binding_name() -> &'static str {
        "sessionInput"
    }

    /// Original checked TYPE metadata, without mounting or exposing the value.
    pub fn type_prototype(
        &self,
    ) -> &Arc<tidepool_toolchain::checked_cell::ExactHostBindingPrototype> {
        &self.prototype
    }

    pub fn input_type(&self) -> &str {
        &self.input_type
    }

    pub fn type_evidence(&self) -> &Arc<super::prepared::SiteTypeEvidence> {
        &self.type_evidence
    }

    pub fn progress_type_witness(
        &self,
    ) -> Option<Arc<tidepool_toolchain::checked_cell::CanonicalInputTypeWitness>> {
        self.progress_type_witness.clone()
    }
}

/// A progress root and its canonical type captured from the same authenticated
/// parked helper call. Callers cannot pair an arbitrary root with a witness.
#[derive(Debug)]
pub struct RuntimeProgressPublication {
    custody: RootCustody,
    type_witness: Arc<tidepool_toolchain::checked_cell::CanonicalInputTypeWitness>,
}

static_assertions::assert_not_impl_any!(RuntimeProgressPublication: Clone, Copy);

impl RuntimeProgressPublication {
    pub fn into_parts(
        self,
    ) -> (
        RootCustody,
        Arc<tidepool_toolchain::checked_cell::CanonicalInputTypeWitness>,
    ) {
        (self.custody, self.type_witness)
    }
}

/// One result value and its canonical type, issued jointly from an
/// authenticated parked publication and owned by the machine's root realm.
#[derive(Debug)]
pub struct RuntimeResultPublication {
    custody: RootCustody,
    type_witness: Arc<tidepool_toolchain::checked_cell::CanonicalInputTypeWitness>,
}

static_assertions::assert_not_impl_any!(RuntimeResultPublication: Clone, Copy);

impl RuntimeResultPublication {
    pub fn custody(&self) -> &RootCustody {
        &self.custody
    }
    pub fn type_witness(
        &self,
    ) -> &Arc<tidepool_toolchain::checked_cell::CanonicalInputTypeWitness> {
        &self.type_witness
    }
    /// The destination lease and incorporated root must share their issuer.
    pub fn belongs_to_bindings(&self, lease: &BindingLease) -> bool {
        Arc::ptr_eq(&self.custody.cleanup.0, &lease.cleanup.0)
    }
}

/// Typed transport preserves joint value/type issuance across machines.
#[must_use = "a result parcel must be imported or deliberately dropped"]
pub struct RuntimeResultParcel {
    parcel: ResidentParcel,
    type_witness: Arc<tidepool_toolchain::checked_cell::CanonicalInputTypeWitness>,
}

static_assertions::assert_not_impl_any!(RuntimeResultParcel: Clone, Copy);

/// One affine original input paired with a fresh type-interface reservation.
pub struct RuntimeActivationInputAdmission {
    reservation: Arc<super::RuntimeBindingInterfaceReservation>,
    run_context: SessionRunContext,
    private: Option<(
        Arc<super::PrivateExecutionAdmission>,
        Arc<super::PrivatePreparationSnapshot>,
    )>,
    // Private preparation can release native source work before the input drops.
    input: RuntimeActivationInput,
}

impl RuntimeActivationInputAdmission {
    pub fn reservation(&self) -> &Arc<super::RuntimeBindingInterfaceReservation> {
        &self.reservation
    }
}

static_assertions::assert_not_impl_any!(RuntimeActivationInputAdmission: Clone, Copy);

/// A committed original live binding. Type authority does not authorize preview
/// code; that executable is admitted separately after this mount.
pub struct MountedActivationInput {
    original_source: Arc<super::RuntimeOriginalSource>,
    interface: Arc<tidepool_toolchain::checked_cell::ExactHostBindingInterface>,
    original_execution: Arc<tidepool_toolchain::declaration_join::OriginalExecutionEvidence>,
    renderer_owner: Arc<OriginalDisplayOwner>,
    binding: SessionVarId,
    scope: ScopeId,
    handle: PreparedHandle,
    visibility: super::PublicVisibilitySnapshot,
    run_context: SessionRunContext,
}

impl MountedActivationInput {
    pub fn binding(&self) -> SessionVarId {
        self.binding
    }
    pub fn interface(&self) -> &Arc<tidepool_toolchain::checked_cell::ExactHostBindingInterface> {
        &self.interface
    }
}

static_assertions::assert_not_impl_any!(MountedActivationInput: Clone, Copy);

/// A pure preview is admitted only after binding. It retains original executable
/// evidence independently of the recipient's selected authored source layer.
pub struct RuntimeActivationPreviewAdmission {
    owner: Arc<super::admission::RuntimeAdmissionOwner>,
    owner_epoch: u64,
    mounted: MountedActivationInput,
    view: super::SessionCompileView,
    view_digest: [u8; 32],
    generation: Generation,
    digest: [u8; 32],
    scope_lease: Arc<super::RuntimeLexicalScopeLease>,
    pub(super) image_registry: Arc<ImageRegistry>,
    phase: AtomicU8,
}

const PREVIEW_FRESH: u8 = 0;
const PREVIEW_BOUND: u8 = 1;
const PREVIEW_CONSUMED: u8 = 2;

/// Exclusive right to run one preview admission. Binding claims it exactly
/// once; execution spends it after the non-consuming admission and lease
/// checks. The token is deliberately not copyable.
pub(super) struct BoundActivationPreview {
    admission: Arc<RuntimeActivationPreviewAdmission>,
}

impl BoundActivationPreview {
    pub(super) fn admission(&self) -> &RuntimeActivationPreviewAdmission {
        &self.admission
    }
    /// Spend the bound admission exactly once.
    pub(super) fn try_consume(&self) -> Result<SpentActivationPreview, ResidentError> {
        self.admission
            .with_open_sources(|| {
                self.admission.phase.compare_exchange(
                    PREVIEW_BOUND,
                    PREVIEW_CONSUMED,
                    Ordering::AcqRel,
                    Ordering::Acquire,
                )
            })
            .map_err(SessionError::SourceAdmission)?
            .map_err(|_| ResidentError::ActivationPreviewRefused {
                binding: self.admission.mounted.binding,
            })?;
        Ok(SpentActivationPreview {
            admission: Arc::clone(&self.admission),
        })
    }
}

/// Proof that the affine admission was spent. The installation seam accepts
/// preview code through this token, so a spent admission cannot be re-admitted
/// by presenting its proof again.
pub(super) struct SpentActivationPreview {
    admission: Arc<RuntimeActivationPreviewAdmission>,
}

impl SpentActivationPreview {
    pub(super) fn admission(&self) -> &RuntimeActivationPreviewAdmission {
        &self.admission
    }
}

impl RuntimeActivationPreviewAdmission {
    pub fn original_source(&self) -> Arc<super::RuntimeOriginalSource> {
        self.mounted.original_source.clone()
    }

    pub(super) fn with_open_sources<T>(
        &self,
        action: impl FnOnce() -> T,
    ) -> Result<T, super::SourceAdmissionError> {
        self.mounted
            .original_source
            .with_open_target(&self.scope_lease, action)
    }

    pub fn source_lease(&self) -> Arc<super::RuntimeLexicalScopeLease> {
        self.scope_lease.clone()
    }
    pub(super) fn mounted_scope(&self) -> ScopeId {
        self.mounted.scope
    }
    pub(super) fn is_consumed(&self) -> bool {
        self.phase.load(Ordering::Acquire) == PREVIEW_CONSUMED
    }
    pub(super) fn binding(&self) -> SessionVarId {
        self.mounted.binding
    }
    /// Claim the sole right to bind this admission. Concurrent binders race on
    /// this transition; exactly one observes the fresh phase.
    pub(super) fn try_bind(self: &Arc<Self>) -> Result<BoundActivationPreview, ResidentError> {
        self.with_open_sources(|| {
            self.phase.compare_exchange(
                PREVIEW_FRESH,
                PREVIEW_BOUND,
                Ordering::AcqRel,
                Ordering::Acquire,
            )
        })
        .map_err(SessionError::SourceAdmission)?
        .map_err(|_| ResidentError::ActivationPreviewRefused {
            binding: self.mounted.binding,
        })?;
        Ok(BoundActivationPreview {
            admission: Arc::clone(self),
        })
    }

    pub fn view(&self) -> &super::SessionCompileView {
        &self.view
    }
    pub fn digest(&self) -> [u8; 32] {
        self.digest
    }
    pub fn generation(&self) -> Generation {
        self.generation
    }
    pub fn input_interface(
        &self,
    ) -> &Arc<tidepool_toolchain::checked_cell::ExactHostBindingInterface> {
        &self.mounted.interface
    }
}

/// Immutable renderer code and its compiler proof, independent of a child mount.
#[derive(Debug)]
pub struct CompiledActivationRenderer {
    pub(super) compiled: super::turn::CompiledTurn,
    pub(super) proof: Arc<tidepool_toolchain::activation_preview::ExactCompiledActivationPreview>,
    pub(super) native: ActivationRendererNative,
}

#[derive(Debug)]
pub(super) enum ActivationRendererNative {
    Renderable(NativeImageBundle),
    Opaque,
}

impl ActivationRendererNative {
    fn target_image_instance(&self) -> Option<u64> {
        match self {
            Self::Renderable(bundle) => bundle.target_image_instance(),
            Self::Opaque => None,
        }
    }

    fn image_instances(&self) -> Vec<u64> {
        match self {
            Self::Renderable(bundle) => bundle.image_instances().collect(),
            Self::Opaque => Vec::new(),
        }
    }
}

#[derive(Debug)]
pub enum SharedActivationRenderer {
    Renderable(Arc<CompiledActivationRenderer>),
    Opaque(Arc<CompiledActivationRenderer>),
    OriginalDisplayEvidenceUnavailable,
}

/// Fresh affine permission to apply retained renderer code to one mounted value.
pub struct CompiledActivationPreview {
    pub(super) bound: BoundActivationPreview,
    pub(super) renderer: Arc<CompiledActivationRenderer>,
}

impl CompiledActivationPreview {
    pub fn proof(
        &self,
    ) -> &Arc<tidepool_toolchain::activation_preview::ExactCompiledActivationPreview> {
        &self.renderer.proof
    }
    pub(super) fn admission(&self) -> &RuntimeActivationPreviewAdmission {
        self.bound.admission()
    }
}

static_assertions::assert_not_impl_any!(CompiledActivationPreview: Clone, Copy);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct ActivationRendererKey {
    witness: [u8; 32],
    payload: [u8; 32],
    recipe: [u8; 32],
    budget: u64,
}

#[derive(Debug)]
struct RendererSlot<T, E> {
    state: Mutex<RendererSlotState<T, E>>,
    changed: tokio::sync::watch::Sender<()>,
}

#[derive(Debug)]
enum RendererSlotState<T, E> {
    Empty,
    Compiling,
    Ready(Arc<T>),
    Terminal(Arc<RendererProductionFailure<E>>),
}

impl<T, E> RendererSlot<T, E> {
    fn new() -> Arc<Self> {
        let (changed, _) = tokio::sync::watch::channel(());
        Arc::new(Self {
            state: Mutex::new(RendererSlotState::Empty),
            changed,
        })
    }

    fn acquire(self: &Arc<Self>) -> RendererAccess<T, E> {
        let mut state = self.state.lock();
        match &*state {
            RendererSlotState::Ready(value) => RendererAccess::Ready(value.clone()),
            RendererSlotState::Terminal(failure) => RendererAccess::Terminal(failure.clone()),
            RendererSlotState::Compiling => RendererAccess::Wait(RendererWaiter {
                slot: self.clone(),
                changed: self.changed.subscribe(),
            }),
            RendererSlotState::Empty => {
                *state = RendererSlotState::Compiling;
                RendererAccess::Produce(RendererProduction {
                    slot: Some(self.clone()),
                    native: RendererNativeState::Idle,
                })
            }
        }
    }
}

pub enum RendererAccess<T, E> {
    Ready(Arc<T>),
    Produce(RendererProduction<T, E>),
    Wait(RendererWaiter<T, E>),
    Terminal(Arc<RendererProductionFailure<E>>),
}

/// Native renderer action, including a failed action, bound to its compiler owner.
/// Only runtime compilation constructs this value; it has no public constructor.
pub struct PreparedRenderer<T> {
    value: T,
    origin: crate::CompilerTransactionOrigin,
}

impl<T> PreparedRenderer<T> {
    pub(super) fn prepare(
        action: impl FnOnce() -> T,
    ) -> Result<Self, crate::CompilerTransactionPublicationError> {
        let origin = crate::CompilerTransactionOrigin::current()
            .ok_or(crate::CompilerTransactionPublicationError::MissingOwner)?;
        let value = action();
        Ok(Self { value, origin })
    }
}

#[derive(Debug)]
pub enum RendererProductionFailure<E> {
    Compile(E),
    ProducerLost {
        origin: crate::CompilerTransactionOrigin,
    },
    CloseUnconfirmed {
        close: crate::CompilerTransactionClose,
        action_error: Option<E>,
    },
    Publication {
        error: crate::CompilerTransactionPublicationError,
        close: crate::CompilerTransactionClose,
        action_error: Option<E>,
    },
}

impl<E: std::fmt::Display> std::fmt::Display for RendererProductionFailure<E> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Compile(error) => write!(formatter, "{error}"),
            Self::ProducerLost { origin } => {
                write!(formatter, "renderer producer disappeared after starting compiler scope {origin:?}; settlement was not observed")
            }
            Self::CloseUnconfirmed {
                close,
                action_error,
            } => {
                write!(formatter, "compiler close is unconfirmed: {close:?}")?;
                if let Some(error) = action_error {
                    write!(formatter, "; primary action failed: {error}")?;
                }
                Ok(())
            }
            Self::Publication {
                error,
                close,
                action_error,
            } => {
                write!(
                    formatter,
                    "compiler publication failed: {error}; close: {close:?}"
                )?;
                if let Some(error) = action_error {
                    write!(formatter, "; primary action failed: {error}")?;
                }
                Ok(())
            }
        }
    }
}

/// Move this affine lease into the compiler's blocking owner. Publication and
/// retry require its settled transaction; a started producer lost before
/// settlement retains terminal evidence for all observers.
pub struct RendererProduction<T, E> {
    slot: Option<Arc<RendererSlot<T, E>>>,
    native: RendererNativeState,
}

enum RendererNativeState {
    Idle,
    Started(crate::CompilerTransactionOrigin),
}

impl<T, E> RendererProduction<T, E> {
    /// Observe this production without acquiring another producer or its stop authority.
    pub fn waiter(&self) -> RendererWaiter<T, E> {
        let slot = self.slot.as_ref().expect("one renderer producer");
        let _state = slot.state.lock();
        RendererWaiter {
            slot: slot.clone(),
            changed: slot.changed.subscribe(),
        }
    }

    pub fn begin_native(&mut self) -> Result<(), crate::CompilerTransactionPublicationError> {
        let origin = crate::CompilerTransactionOrigin::current()
            .ok_or(crate::CompilerTransactionPublicationError::MissingOwner)?;
        match &self.native {
            RendererNativeState::Idle => self.native = RendererNativeState::Started(origin),
            RendererNativeState::Started(previous) if previous == &origin => {}
            RendererNativeState::Started(_) => {
                return Err(crate::CompilerTransactionPublicationError::DifferentOwner);
            }
        }
        Ok(())
    }

    pub fn settle_native(
        mut self,
        outcome: crate::CompilerTransactionSettled<Result<PreparedRenderer<Result<T, E>>, E>>,
    ) -> Result<Arc<T>, Arc<RendererProductionFailure<E>>> {
        let owner_error = match &self.native {
            RendererNativeState::Started(origin) if outcome.belongs_to(origin) => None,
            RendererNativeState::Started(_) => {
                Some(crate::CompilerTransactionPublicationError::DifferentOwner)
            }
            RendererNativeState::Idle => {
                Some(crate::CompilerTransactionPublicationError::MissingOwner)
            }
        };
        let issued = outcome.action().is_ok();
        let belongs_to_owner = outcome
            .action()
            .as_ref()
            .is_ok_and(|prepared| outcome.belongs_to(&prepared.origin));
        let owner_error = owner_error.or_else(|| {
            if !issued {
                Some(crate::CompilerTransactionPublicationError::MissingOwner)
            } else if !belongs_to_owner {
                Some(crate::CompilerTransactionPublicationError::DifferentOwner)
            } else {
                None
            }
        });
        let outcome = outcome.into_outcome();
        let action = outcome.action.and_then(|prepared| prepared.value);
        if let Some(error) = owner_error {
            return Err(
                self.finish_terminal(RendererProductionFailure::Publication {
                    error,
                    close: outcome.close,
                    action_error: action.err(),
                }),
            );
        }
        match outcome.close {
            crate::CompilerTransactionClose::Clean
            | crate::CompilerTransactionClose::NotStarted => {
                self.native = RendererNativeState::Idle;
                match action {
                    Ok(value) => Ok(self.publish(value)),
                    Err(error) => Err(Arc::new(RendererProductionFailure::Compile(error))),
                }
            }
            close @ (crate::CompilerTransactionClose::Unconfirmed(_)
            | crate::CompilerTransactionClose::Retired(_)) => Err(self.finish_terminal(
                RendererProductionFailure::CloseUnconfirmed {
                    close,
                    action_error: action.err(),
                },
            )),
        }
    }

    fn finish_terminal(
        mut self,
        failure: RendererProductionFailure<E>,
    ) -> Arc<RendererProductionFailure<E>> {
        let failure = Arc::new(failure);
        let slot = self.slot.take().expect("one renderer producer");
        *slot.state.lock() = RendererSlotState::Terminal(failure.clone());
        slot.changed.send_replace(());
        failure
    }

    fn publish(mut self, value: T) -> Arc<T> {
        let value = Arc::new(value);
        let slot = self.slot.take().expect("one renderer producer");
        *slot.state.lock() = RendererSlotState::Ready(value.clone());
        slot.changed.send_replace(());
        value
    }
}

impl<T, E> Drop for RendererProduction<T, E> {
    fn drop(&mut self) {
        if let Some(slot) = self.slot.take() {
            *slot.state.lock() = match self.native {
                RendererNativeState::Idle => RendererSlotState::Empty,
                RendererNativeState::Started(ref origin) => {
                    RendererSlotState::Terminal(Arc::new(RendererProductionFailure::ProducerLost {
                        origin: origin.clone(),
                    }))
                }
            };
            slot.changed.send_replace(());
        }
    }
}

pub struct RendererWaiter<T, E> {
    slot: Arc<RendererSlot<T, E>>,
    changed: tokio::sync::watch::Receiver<()>,
}

impl<T, E> RendererWaiter<T, E> {
    /// Inspect retained terminal evidence after the producer's task has joined.
    pub fn failure(&self) -> Option<Arc<RendererProductionFailure<E>>> {
        match &*self.slot.state.lock() {
            RendererSlotState::Terminal(failure) => Some(failure.clone()),
            _ => None,
        }
    }

    pub async fn wait(mut self) -> RendererAccess<T, E> {
        self.changed
            .changed()
            .await
            .expect("renderer slot owns notification sender");
        self.slot.acquire()
    }
}

impl RuntimeActivationPreviewAdmission {
    pub fn acquire_renderer(
        &self,
        template_source: &str,
        budget: u64,
    ) -> Result<
        RendererAccess<SharedActivationRenderer, super::turn::ActivationRendererFailure>,
        ResidentError,
    > {
        let witness = self
            .mounted
            .interface
            .original_input_type()
            .expect("mounted original input");
        let key = ActivationRendererKey {
            witness: witness.commitment(),
            payload: witness.metadata_digest(),
            recipe: *blake3::hash(template_source.as_bytes()).as_bytes(),
            budget,
        };
        let mut renderers = self.mounted.renderer_owner.renderers.lock();
        if renderers.len() >= 4096 && !renderers.contains_key(&key) {
            return Err(ResidentError::ActivationPreviewRefused {
                binding: self.mounted.binding,
            });
        }
        let slot = renderers
            .entry(key)
            .or_insert_with(RendererSlot::new)
            .clone();
        drop(renderers);
        Ok(slot.acquire())
    }

    pub fn original_context_digest(&self) -> [u8; 32] {
        self.mounted.renderer_owner.identity
    }

    pub fn original_execution_digest(&self) -> [u8; 32] {
        self.mounted.original_execution.identity()
    }

    pub fn original_display_context(
        &self,
    ) -> Option<&Arc<tidepool_toolchain::activation_preview::OriginalDisplayContext>> {
        self.mounted.renderer_owner.display.as_ref()
    }

    pub fn matches_original_display(
        &self,
        proof: &tidepool_toolchain::activation_preview::ExactCompiledActivationPreview,
    ) -> bool {
        self.mounted
            .renderer_owner
            .display
            .as_ref()
            .is_some_and(|display| {
                display.same_authenticated_display(proof.original_display_context())
                    && display.matches_prototype(self.input_interface().prototype())
            })
    }
}

impl RootCustody {
    /// Wrap a handle minted by the resident session.
    fn new(
        handle: ValueHandle,
        cleanup: Arc<CustodyCleanup>,
        provenance: Arc<ProgramProvenance>,
    ) -> Self {
        RootCustody {
            handle: Some(handle),
            provenance,
            child_borrow: None,
            cleanup: CustodyLease::new(cleanup),
        }
    }

    #[must_use]
    pub fn provenance(&self) -> &ProgramProvenance {
        &self.provenance
    }

    /// Source selections follow their issuing compiler through live installers.
    /// Site metadata and native inventory alone cannot issue a source selection.
    pub fn published_source_original_selections(&self) -> &[super::RuntimePublishedSource] {
        &self.provenance.source_originals
    }

    fn checked_handle(&self, cleanup: &Arc<CustodyCleanup>) -> Result<ValueHandle, ResidentError> {
        if self.child_borrow.is_some() {
            return Err(ResidentError::UnauthenticatedChildCallback);
        }
        if !Arc::ptr_eq(&self.cleanup.0, cleanup) {
            return Err(ResidentError::ForeignCustody);
        }
        Ok(self
            .handle
            .expect("live custody always contains its handle"))
    }

    fn into_transfer(mut self) -> CustodyTransfer {
        let Some(handle) = self.handle.take() else {
            unreachable!("live custody always contains its handle");
        };
        CustodyTransfer {
            handle,
            provenance: Arc::clone(&self.provenance),
            committed: false,
            cleanup: self.cleanup.clone(),
        }
    }
}

impl Drop for RootCustody {
    fn drop(&mut self) {
        if let Some(handle) = self.handle.take() {
            self.cleanup.enqueue(handle);
        }
    }
}

/// Retains exact binding identities while compiled work waits to execute.
/// Drop uses the session's handle cleanup queue, including cancellation before
/// prepared work is returned. Reclamation occurs on the next session entry or
/// at teardown, as it does for a dropped value handle.
#[must_use]
#[derive(Debug)]
pub struct BindingLease {
    retained: Vec<SessionVarId>,
    cleanup: CustodyLease,
}

impl BindingLease {
    /// Exact roots retained by the binding owner's dependency-closure admission.
    pub fn retained_bindings(&self) -> &[SessionVarId] {
        &self.retained
    }
}

/// Exact private mount custody. Refused acceptance and retirement keep the
/// original write available; abandonment transfers it to this session's queue.
#[must_use]
pub struct PrivateHostBindingLease {
    retained: Option<AbandonedPrivateHostBinding>,
    cleanup: CustodyLease,
    owner_stamp: super::OwnerStamp,
    execution: Weak<super::PrivateExecutionAdmission>,
}

struct AbandonedPrivateHostBinding {
    write: super::PendingHostValueWrite,
}

impl PrivateHostBindingLease {
    pub fn owner_stamp(&self) -> &super::OwnerStamp {
        &self.owner_stamp
    }

    pub fn write(&self) -> Option<&super::PendingHostValueWrite> {
        self.retained.as_ref().map(|retained| &retained.write)
    }

    pub fn accept(&mut self) -> Result<(), SessionError> {
        let retained = self
            .retained
            .as_mut()
            .ok_or(SessionError::StaleStagedDeclaration)?;
        retained.write.accept_original_mount()?;
        self.retained.take();
        Ok(())
    }
}

impl Drop for PrivateHostBindingLease {
    fn drop(&mut self) {
        if let Some(retained) = self.retained.take() {
            self.cleanup.private_host_bindings.lock().push(retained);
        }
    }
}

/// One installed startup program awaiting its actor's durable application
/// boundary. The capsule owns its original install pin and cannot be cloned.
#[must_use]
#[derive(Debug)]
pub struct PreparedStartupEntry {
    program: Option<ProgramId>,
    source_keys: tidepool_codegen::binding_table::SourceScopeAdmission,
    provenance: Arc<ProgramProvenance>,
    admitted: super::PublicVisibilitySnapshot,
    realm: RealmId,
    cleanup: Arc<CustodyCleanup>,
    compile_identity: StartupCompileIdentity,
    // Drop queues the program, then provenance releases, before custody signals.
    _lease: BindingLease,
}

#[derive(Debug)]
enum StartupCompileIdentity {
    Issued(Arc<tidepool_toolchain::artifacts::SealedOriginalCompileInput>),
    #[cfg(test)]
    Fixture,
}

impl PreparedStartupEntry {
    /// Replay-eligible input observation for journal continuity. Completed
    /// originals with untracked inputs can execute without this observation.
    pub fn compile_input_identity(&self) -> Option<&str> {
        match &self.compile_identity {
            StartupCompileIdentity::Issued(identity) => identity.replay_eligible_identity(),
            #[cfg(test)]
            StartupCompileIdentity::Fixture => Some("test-startup-fixture"),
        }
    }
}

/// Neither a scope description nor a raw TurnCode can construct this capsule.
#[must_use]
pub struct PreparedSourceStartupEntry {
    installation_scope: Arc<super::RuntimeLexicalScopeLease>,
    original_source: Arc<super::RuntimeOriginalSource>,
    // On abandonment, source and installation release precede the final custody drop.
    entry: PreparedStartupEntry,
}

impl PreparedSourceStartupEntry {
    /// Issue a publication only for the exact compiler input installed with
    /// this runtime source. Equal source bytes do not identify that input.
    pub fn published_source_original(
        &self,
        source: &super::PreparedSourceEntry,
        revision: &str,
        root: &tidepool_toolchain::declaration_join::ExactModuleIdentity,
    ) -> Result<super::InstalledSourcePublication, ResidentError> {
        if !matches!(&self.entry.compile_identity, StartupCompileIdentity::Issued(issued)
            if Arc::ptr_eq(issued, source.ordinary_original_compile_input()))
        {
            return Err(ResidentError::UnsealedStartupEntry);
        }
        Ok(super::InstalledSourcePublication {
            selection: source
                .published_source_original_selection(revision, root)
                .map_err(SessionError::Compile)?,
            origin: self.original_source.clone(),
        })
    }

    pub fn installation_scope(&self) -> &Arc<super::RuntimeLexicalScopeLease> {
        &self.installation_scope
    }
}

static_assertions::assert_not_impl_any!(PreparedSourceStartupEntry: Clone, Copy);

static_assertions::assert_not_impl_any!(PreparedStartupEntry: Clone, Copy);

#[derive(Debug)]
struct AbandonedStartupEntry {
    program: ProgramId,
    scope: ScopeId,
    source_keys: tidepool_codegen::binding_table::SourceScopeAdmission,
}

impl Drop for PreparedStartupEntry {
    fn drop(&mut self) {
        if let Some(program) = self.program.take() {
            self.cleanup
                .startup_entries
                .lock()
                .push(AbandonedStartupEntry {
                    program,
                    scope: self.admitted.scope,
                    source_keys: std::mem::take(&mut self.source_keys),
                });
        }
        // The existing binding lease releases custody and signals cleanup
        // after the abandoned native program has entered the queue.
    }
}

#[derive(thiserror::Error, Debug)]
pub enum BindingAliasError {
    #[error("binding alias lease belongs to a different resident session")]
    ForeignLease,
    #[error("binding alias source {0:?} is not retained by its lease")]
    SourceNotLeased(SessionVarId),
    #[error("binding alias source {0:?} is not materialized")]
    MissingSource(SessionVarId),
    #[error("binding alias source {binding:?} belongs to scope {actual:?}, not {expected:?}")]
    WrongScope {
        binding: SessionVarId,
        actual: ScopeId,
        expected: ScopeId,
    },
    #[error("binding alias identity {0:?} is already materialized")]
    IdentityInUse(SessionVarId),
    #[error("binding alias compiler module does not match its reserved generation")]
    WrongModule,
    #[error("binding alias generation does not supersede the visible name")]
    StaleGeneration,
}

impl Drop for BindingLease {
    fn drop(&mut self) {
        self.cleanup
            .binding_leases
            .lock()
            .push(std::mem::take(&mut self.retained));
    }
}

impl PersistentSession {
    /// Retain exact values, including reserved IDs that will materialize at
    /// capture commit. Drop uses the resident owner's existing cleanup queue.
    pub(super) fn lease_binding_ids(
        &mut self,
        ids: impl IntoIterator<Item = SessionVarId>,
    ) -> BindingLease {
        BindingLease {
            retained: self.acquire_binding_leases(ids).into_iter().collect(),
            cleanup: CustodyLease::new(Arc::clone(&self.custody_cleanup)),
        }
    }
}

/// Counts external ownership independently of temporary Arc references. Drop
/// implementations enqueue their cleanup first; this field then releases the
/// count before waking the owner, including committed transfers.
#[derive(Debug)]
struct CustodyLease(Arc<CustodyCleanup>);

/// Finite work retained outside the exclusive machine checkout. Only the real
/// resident owner issues its first lease; clones extend already-counted work.
#[derive(Clone, Debug)]
pub struct ResidentSessionResidency(CustodyLease);

impl ResidentSessionResidency {
    pub(super) fn validate_for(&self, session: &PersistentSession) -> Result<(), SessionError> {
        if Arc::ptr_eq(&self.0 .0, &session.custody_cleanup) {
            Ok(())
        } else {
            Err(SessionError::ForeignSessionResidency)
        }
    }
}

impl CustodyLease {
    fn new(cleanup: Arc<CustodyCleanup>) -> Self {
        cleanup.external_leases.fetch_add(1, Ordering::Relaxed);
        Self(cleanup)
    }
}

impl Clone for CustodyLease {
    fn clone(&self) -> Self {
        Self::new(Arc::clone(&self.0))
    }
}

impl std::ops::Deref for CustodyLease {
    type Target = CustodyCleanup;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl Drop for CustodyLease {
    fn drop(&mut self) {
        let previous = self.external_leases.fetch_sub(1, Ordering::AcqRel);
        debug_assert!(previous > 0, "external custody accounting underflow");
        self.notify_cleanup();
    }
}

#[derive(Default)]
pub(super) struct CustodyCleanup {
    abandoned: Mutex<Vec<ValueHandle>>,
    binding_leases: Mutex<Vec<Vec<SessionVarId>>>,
    notify: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
    external_leases: AtomicUsize,
    startup_entries: Mutex<Vec<AbandonedStartupEntry>>,
    private_host_bindings: Mutex<Vec<AbandonedPrivateHostBinding>>,
}

impl CustodyCleanup {
    fn enqueue(&self, handle: ValueHandle) {
        self.abandoned.lock().push(handle);
    }

    fn notify_cleanup(&self) {
        let notify = self.notify.lock().clone();
        if let Some(notify) = notify {
            notify();
        }
    }

    fn set_notifier(&self, notify: Arc<dyn Fn() + Send + Sync>) {
        *self.notify.lock() = Some(notify);
    }

    fn take_all(&self) -> Vec<ValueHandle> {
        std::mem::take(&mut *self.abandoned.lock())
    }
}

impl std::fmt::Debug for CustodyCleanup {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CustodyCleanup")
            .field("abandoned", &self.abandoned.lock().len())
            .field("binding_leases", &self.binding_leases.lock().len())
            .field("has_notifier", &self.notify.lock().is_some())
            .finish()
    }
}

struct CustodyTransfer {
    handle: ValueHandle,
    provenance: Arc<ProgramProvenance>,
    committed: bool,
    // Both rollback and commit release provenance before notifying zero custody.
    cleanup: CustodyLease,
}

impl CustodyTransfer {
    fn commit(mut self) {
        self.committed = true;
    }

    fn into_custody(mut self) -> RootCustody {
        self.committed = true;
        RootCustody::new(
            self.handle,
            Arc::clone(&self.cleanup.0),
            Arc::clone(&self.provenance),
        )
    }
}

impl Drop for CustodyTransfer {
    fn drop(&mut self) {
        if !self.committed {
            self.cleanup.enqueue(self.handle);
        }
    }
}

/// A parked turn's own completion obligation, carried on the token
/// [`ResidentSession::run_with_sites`]/[`ResidentSession::run_bind_with_sites`]/[`ResidentSession::run_rooted_entry`]
/// hand back on suspension. The parked continuation retains the actual
/// completion obligation; public holes identify and describe that continuation.
#[derive(Clone, Debug)]
pub struct PlainHole {
    id: String,
}

#[derive(Clone, Debug)]
pub struct BindingHole {
    id: String,
}

#[derive(Clone, Debug)]
pub struct ProjectedBindingHole {
    id: String,
}

/// An observation of a parked turn. The session's actual parked record owns
/// the binding, scope and checked completion obligation used on resume.
#[derive(Clone, Debug)]
pub enum ResidentHole {
    Plain(PlainHole),
    Binding(BindingHole),
    ProjectedBinding(ProjectedBindingHole),
}

impl ResidentHole {
    pub fn cont_id(&self) -> &str {
        match self {
            ResidentHole::Plain(h) => &h.id,
            ResidentHole::Binding(h) => &h.id,
            ResidentHole::ProjectedBinding(h) => &h.id,
        }
    }

    fn mint(id: String, seed: &HoleSeed) -> Self {
        match &seed.obligation {
            HoleObligation::Plain(_) => ResidentHole::Plain(PlainHole { id }),
            HoleObligation::Binding { .. } => ResidentHole::Binding(BindingHole { id }),
            HoleObligation::ProjectedBinding { .. } => {
                ResidentHole::ProjectedBinding(ProjectedBindingHole { id })
            }
        }
    }

    /// Identify a continuation retained by the resident owner. Its original
    /// completion obligation is recovered from that exact parked record.
    pub fn plain(cont_id: impl Into<String>) -> Self {
        ResidentHole::Plain(PlainHole { id: cont_id.into() })
    }
}

/// The id-free completion obligation and optional checked owner retained
/// when [`ResidentSession::classify_parked`] mints a hole. A completion owner
/// accompanies exactly one obligation; it cannot wrap another checked seed.
#[derive(Clone)]
struct HoleSeed {
    lexical_scope: ScopeId,
    obligation: HoleObligation,
    checked: HoleCheckedAuthority,
}

#[derive(Clone, Default)]
enum HoleCheckedAuthority {
    #[default]
    None,
    Root(Arc<CheckedTurnCompletion>),
    BorrowedChild(ChildCallbackCustody),
}

impl HoleCheckedAuthority {
    fn root(&self) -> Option<&Arc<CheckedTurnCompletion>> {
        match self {
            Self::Root(root) => Some(root),
            Self::None | Self::BorrowedChild(_) => None,
        }
    }

    fn child_borrow(&self, kind: ChildBorrowKind) -> Option<CheckedItemBorrow> {
        match self {
            Self::Root(root) => Some(root.child_borrow(kind)),
            Self::BorrowedChild(child) => {
                child.checked.as_ref().map(|borrow| borrow.descendant(kind))
            }
            Self::None => None,
        }
    }
}

/// Exact callback origin is independent of the checked root item's ancestry.
/// A synchronous scope still requires its immediate parent frame when its
/// effective checked ancestry is green.
#[derive(Clone, Debug)]
struct ChildCallbackCustody {
    parent: ContinuationId,
    lexical_scope: ScopeId,
    parent_realm: RealmId,
    relationship: ChildBorrowKind,
    checked: Option<CheckedItemBorrow>,
}

enum ResumeObservation {
    Original,
    ToolPresentation,
}

#[derive(Clone)]
enum HoleObligation {
    Plain(ResultObservation),
    Binding {
        binder: BoundBinder,
        generation: Generation,
    },
    ProjectedBinding {
        binders: Vec<BoundBinder>,
        generation: Generation,
    },
}

/// The classified result of driving a resident turn to its first yield.
///
/// The suspend-and-completion shape mirrors [`super::TurnOutcome`], but a
/// resident turn is driven by direct `run_*` calls (not the oneshot engine), so
/// this is a distinct, smaller enum: no `Paused`/`TimedOut` (timeout-yield is
/// permanently excluded from the stowable resident path, by design),
/// and completion distinguishes value-producing turns from projected binds
/// whose products were installed directly into the lexical scope.
// `Completed`'s `EvalResult` is the large variant; this is a transient
// boundary carrier destructured immediately by the caller, so the size
// asymmetry is inherent, not a leak.
#[derive(Debug)]
#[allow(clippy::large_enum_variant)]
pub enum ResidentOutcome {
    /// The turn ran to completion. `result` is the bridged result value; the
    /// machine is back in its slot, ready for the next turn.
    Completed {
        output: Vec<String>,
        result: EvalResult,
    },
    /// Effects completed and any projected bindings were installed. The
    /// caller requested no presentation of the return value.
    CompletedWithoutResult { output: Vec<String> },
    /// An already-issued checked return completed after its exact source
    /// retirement. Its semantic result survives; captured bindings were discarded.
    SupersededReturn {
        output: Vec<String>,
        result: Option<EvalResult>,
        bindings: Vec<super::DiscardedPrivateBinding>,
    },
    /// The turn suspended at an `Ask`. The machine holds the continuation
    /// internally (stowed as data); call [`ResidentSession::resume`] with the
    /// answer. `request` is the bridged `Ask` request; `hole` is the minted
    /// continuation id.
    Suspended {
        output: Vec<String>,
        hole: ResidentHole,
        request: HaskellValue,
    },
    /// A handler claimed this request and prepared owned external work. The
    /// frame remains parked; a host runs `work` and resumes `hole` with its
    /// structural response after the machine checkout has been released.
    Deferred {
        output: Vec<String>,
        hole: ResidentHole,
        request: HaskellValue,
        work: DeferredEffect,
    },
}

/// Exact continuation changes made during one checked-out host operation.
/// A host can attach an observer while it owns the checkout, so a cancelled
/// caller still learns about a suspension produced by a late blocking run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ResidentContinuationEvent {
    Parked(String),
    Retired(String),
}

/// The failed relationship at an original activation-input boundary.
#[derive(Clone, Debug, thiserror::Error, PartialEq, Eq)]
pub enum ActivationInputRefusal {
    #[error("the original continuation is no longer parked")]
    MissingContinuation,
    #[error("the parked frame has no issued site")]
    MissingParkedSite,
    #[error("the actual parked site is {actual}")]
    SiteMismatch { actual: u64 },
    #[error("the original site metadata is absent")]
    MissingSiteMetadata,
    #[error("canonical witness count {witnesses} differs from input count {inputs}")]
    WitnessArity { inputs: usize, witnesses: usize },
    #[error("expected one canonical input, found {actual}")]
    InputArity { actual: usize },
    #[error("invalid original request layout: {0}")]
    RequestLayout(#[source] crate::RequestInputLayoutError),
    #[error("the installed site has no request type graph")]
    MissingSiteTypeEvidence,
    #[error("the parked frame has no unclaimed live payload")]
    MissingLivePayload,
    #[error("the owned input handle is no longer live")]
    ReleasedHandle,
    #[error("the current runtime context differs from its admission")]
    ContextChanged,
    #[error("the interface is not for an original live input")]
    InterfacePurpose,
    #[error("the interface has another original type prototype")]
    InterfacePrototype,
    #[error("the interface has no original canonical input witness")]
    MissingInterfaceWitness,
    #[error("the interface binder differs from its reserved identity")]
    BinderIdentity,
    #[error("result publication requires the root resource scope")]
    ResultRealm,
    #[error("the parked frame has no result-capture site")]
    MissingCaptureSite,
}

/// Why a resident-session operation was refused or failed.
#[derive(thiserror::Error, Debug)]
pub enum ResidentError {
    #[error("child callback requires its authenticated child invocation")]
    UnauthenticatedChildCallback,
    #[error("child callback was refused ({rejection}); native cleanup also failed ({cleanup})")]
    ChildCallbackCleanup {
        rejection: Box<ResidentError>,
        cleanup: Box<ResidentError>,
    },
    #[error("prepared provenance belongs to another immutable code owner")]
    ProvenanceCodeOwnerMismatch,

    /// Checked items must enter a route that validates their sealed recipe
    /// and owns successful prefix settlement.
    #[error("checked turn requires its authenticated execution route")]
    UnsupportedCheckedTurn,
    #[error("tool presentation requires the original plain protocol continuation")]
    InvalidPresentationContinuation,
    #[error(transparent)]
    BindingAlias(#[from] BindingAliasError),
    /// A rooted value minted by another resident session was presented to
    /// this machine. Handle ids are session-local and must never be resolved
    /// by numeric coincidence.
    #[error("root custody belongs to a different resident session")]
    ForeignCustody,
    #[error("cleanup obligation belongs to another execution, session or incarnation")]
    CleanupOwnerMismatch,
    #[error("request receiver registration carried an invalid site id: {site}")]
    InvalidRequestReceiverSite { site: i64 },
    #[error("request receiver registration escaped its actor realm: expected {expected:?}, parked {actual:?}")]
    RequestReceiverRealmMismatch {
        expected: RealmId,
        actual: Option<RealmId>,
    },
    #[error("request receiver registration has no compiler-issued completion site: requested {site}; issued {issued:?}; observation {observation:?}")]
    UnissuedRequestReceiverSite {
        site: u64,
        issued: std::collections::BTreeSet<u64>,
        observation: Option<Box<YieldSite>>,
    },
    #[error("request receiver registration has no live entry: {hole}")]
    MissingRequestReceiverEntry { hole: String },
    #[error("parked continuation has no original-source site: {hole}")]
    MissingOriginalSourceContinuation { hole: String },
    #[error("site {site} lacks an original runtime source contribution ({known_origins} known)")]
    MissingOriginalSource { site: u64, known_origins: usize },
    #[error("site {site} has {origins} distinct original runtime source owners")]
    AmbiguousOriginalSource { site: u64, origins: usize },
    #[error("activation site {site} refused its original live input: {reason}")]
    InvalidActivationInput {
        site: u64,
        #[source]
        reason: ActivationInputRefusal,
    },
    #[error("activation site {site} lacks its original canonical input type witness")]
    MissingActivationInputWitness { site: u64 },
    #[error("activation site {site} has multiple original execution contexts: {contexts:?}")]
    AmbiguousActivationInputOriginalContext { site: u64, contexts: Vec<[u8; 32]> },
    #[error("activation site {site} lacks compiler-authenticated original input metadata")]
    UnauthenticatedActivationInputWitness { site: u64 },
    #[error("activation site {site} canonical input type differs: original {original:?}, compiled {compiled:?}")]
    ActivationInputTypeMismatch {
        site: u64,
        original: [u8; 32],
        compiled: [u8; 32],
    },
    #[error("activation input {binding:?} was consumed before mount settlement failed: {source}")]
    ActivationInputConsumed {
        binding: SessionVarId,
        #[source]
        source: Box<ResidentError>,
    },
    #[error("activation input {binding:?} is mounted but subsequent preparation failed: {source}")]
    ActivationMountCommitted {
        binding: SessionVarId,
        #[source]
        source: Box<ResidentError>,
    },
    #[error("activation preview {binding:?} no longer has its original mounted input and compiler owner")]
    ActivationPreviewRefused { binding: SessionVarId },
    #[error("prepared startup entry no longer has its original native authority")]
    StaleStartupEntry,
    #[error("startup entry lacks its sealed compiler bundle identity")]
    UnsealedStartupEntry,
    /// A `resume`/`abort` referenced a continuation id that is not among this
    /// session's parked holes. Atomic validate-before-consume: no parked
    /// frame is touched.
    #[error("no continuation {attempted} parked{}", if .pending.is_empty() {
        " (session has no parked continuations)".to_string()
    } else {
        format!(" (parked: {})", .pending.join(", "))
    })]
    WrongContinuation {
        attempted: String,
        pending: Vec<String>,
    },
    /// The turn errored during the run (a runtime fault, a caught panic, or an
    /// ask-protocol error).
    #[error("turn run failed: {0}")]
    Run(RuntimeError),
    /// The resident eval thread could not be spawned (a transient OS
    /// resource failure — thread-limit exhaustion, out of memory). The
    /// session's machine is restored before this is returned; a retry is
    /// safe.
    #[error("failed to spawn resident eval thread: {0}")]
    EvalThread(std::io::Error),
    /// Merging this turn's constructor metadata into the session table hit a
    /// collision (a Haskell-side DataCon-scheme regression, mirroring the repl's
    /// `merge_table`).
    #[error("session DataConTable collision: {0}")]
    TableCollision(String),
    #[error(transparent)]
    ProgramProvenance(#[from] ProgramProvenanceError),
    /// A persistent declaration environment operation failed while materializing a value bind — the
    /// cross-store shadow retract (a value bind evicting a same-name declaration head).
    #[error(transparent)]
    Session(#[from] SessionError),
    /// Native completion produced output, but collection or checked capture failed.
    #[error("{source}")]
    TurnFinalization {
        #[source]
        source: Box<ResidentError>,
        output: Vec<String>,
    },
    /// The prepared engine refused or failed the turn.
    #[error("prepared engine: {0}")]
    Prepared(#[from] PreparedRuntimeError),
}

impl ResidentError {
    /// Transfer completed output once without consuming the typed failure.
    pub fn take_finalization_output(&mut self) -> Vec<String> {
        match self {
            Self::TurnFinalization { output, .. } => std::mem::take(output),
            Self::ActivationInputConsumed { source, .. }
            | Self::ActivationMountCommitted { source, .. } => source.take_finalization_output(),
            Self::ChildCallbackCleanup { rejection, .. } => rejection.take_finalization_output(),
            _ => Vec::new(),
        }
    }

    fn turn_finalization(outcome: ResidentOutcome, source: ResidentError) -> Self {
        let output = match outcome {
            ResidentOutcome::Completed { output, .. }
            | ResidentOutcome::CompletedWithoutResult { output }
            | ResidentOutcome::SupersededReturn { output, .. }
            | ResidentOutcome::Suspended { output, .. }
            | ResidentOutcome::Deferred { output, .. } => output,
        };
        Self::TurnFinalization {
            source: Box::new(source),
            output,
        }
    }
}

/// A failed continuation response classified by the parked frame's ground
/// truth. `Rejected` leaves the original frame available for retry or abort;
/// `Consumed` means delivery crossed the continuation boundary before the
/// resumed computation failed.
#[derive(Debug, thiserror::Error)]
pub enum ResidentResumeError {
    #[error("resident response was rejected before consuming its continuation: {0}")]
    Rejected(ResidentError),
    #[error("resident computation failed after consuming its response: {0}")]
    Consumed(ResidentError),
}

impl ResidentResumeError {
    pub fn into_inner(self) -> ResidentError {
        match self {
            Self::Rejected(error) | Self::Consumed(error) => error,
        }
    }
}

#[cfg(test)]
mod failure_layer_tests {
    use super::*;
    use crate::session::prepared::PreparedFailureStage;
    use crate::session::workbench::WorkbenchFailureLayer;
    use tidepool_codegen::prepared_program::{ExecutionError, ObservationFailure};

    #[test]
    fn prepared_install_refusals_have_the_install_layer() {
        let install =
            ResidentError::Prepared(PreparedRuntimeError::Install(ExecutionError::NotQuiescent));
        let compile = ResidentError::Prepared(PreparedRuntimeError::Compile(
            tidepool_codegen::prepared_program::CompileError::RootBlock,
        ));

        assert_eq!(
            install.failure_facts().layer(),
            Some(WorkbenchFailureLayer::Install)
        );
        assert_eq!(
            compile.failure_facts().layer(),
            Some(WorkbenchFailureLayer::Install)
        );
        assert_eq!(
            PreparedRuntimeError::Install(ExecutionError::NotQuiescent).stage(),
            PreparedFailureStage::Install
        );
    }

    #[test]
    fn prepared_run_observation_and_language_layers_keep_their_meaning() {
        let observation = ResidentError::Prepared(PreparedRuntimeError::Run(
            ExecutionError::Observation(ObservationFailure::AllocationFailed),
        ));
        let language =
            ResidentError::Prepared(PreparedRuntimeError::Run(ExecutionError::NotQuiescent));

        assert_eq!(
            observation.failure_facts().layer(),
            Some(WorkbenchFailureLayer::Observation)
        );
        assert_eq!(language.failure_facts().layer(), None);
        assert_eq!(
            PreparedRuntimeError::Run(ExecutionError::NotQuiescent).stage(),
            PreparedFailureStage::Run
        );
    }
}

/// Complete protocol values feed typed native decoders; presentation values
/// remain bounded observations. The purpose follows a parked continuation.
#[derive(Clone, Copy, Debug)]
enum ResultObservation {
    Discard,
    Presentation,
    Protocol,
}

/// What the prepared arm of a resident turn does with its settled value.
enum PreparedTurnMode<'a> {
    /// Observe the value for its admitted consumer and return it.
    Value(ResultObservation),
    /// Observe the value and bind it into the persistent binding store as `binder`.
    Binding {
        binder: &'a BoundBinder,
        generation: Generation,
    },
    /// The value is the tuple the extractor projected a pattern bind's
    /// binders into: bind its fields, in order, as `binders`.
    Projected {
        binders: &'a [BoundBinder],
        generation: Generation,
    },
}

struct PreparedCheckedTurn {
    prefix: Arc<super::RuntimeCheckedPrefix>,
    execution: Arc<tidepool_toolchain::checked_cell::ExactCompiledItem>,
}

/// Successful installation of the exact result set named by one running item.
/// The affine ticket is retained until its installed values settle the prefix.
pub(crate) struct CapturedCheckedValues {
    ticket: CheckedCaptureTicket,
    values: CapturedCheckedValueSet,
}

static_assertions::assert_not_impl_any!(CapturedCheckedValues: Clone, Copy);

impl CapturedCheckedValues {
    pub(crate) fn into_parts(self) -> (CheckedCaptureTicket, CapturedCheckedValueSet) {
        (self.ticket, self.values)
    }
}

/// Only the resident result consumer constructs this installed evidence.
pub(crate) struct CapturedCheckedValueSet {
    payload: CapturedCheckedValuePayload,
    provenance: Arc<ProgramProvenance>,
}

/// Checked capture staging follows the item's sealed empty/value distinction.
/// A receiving binding owner cannot substitute an absent row for a value set.
pub(super) struct CheckedCaptureStage {
    execution: Arc<tidepool_toolchain::checked_cell::ExactCompiledItem>,
    payload: CheckedCaptureStagePayload,
}

enum CheckedCaptureStagePayload {
    Empty,
    Values {
        row: Arc<tidepool_toolchain::checked_cell::CheckedValueArtifact>,
        staged: super::persistent::StagedCheckedValueInterface,
    },
}

impl CheckedCaptureStage {
    fn prepare(
        session: &PersistentSession,
        ticket: &CheckedCaptureTicket,
    ) -> Result<Self, SessionError> {
        let execution = Arc::clone(ticket.execution());
        let payload = if execution.bound_binder_identities().next().is_none() {
            CheckedCaptureStagePayload::Empty
        } else {
            let generation = Generation(execution.value_generation()?);
            let row = execution
                .value_interface_certificate()
                .filter(|row| row.owner() == SessionModule::val(generation))
                .ok_or(SessionError::StaleStagedDeclaration)?;
            let staged = session.stage_checked_value_interface(Arc::clone(&row))?;
            CheckedCaptureStagePayload::Values { row, staged }
        };
        let stage = Self { execution, payload };
        stage.validate(session, ticket)?;
        Ok(stage)
    }

    fn row(&self) -> Option<&Arc<tidepool_toolchain::checked_cell::CheckedValueArtifact>> {
        match &self.payload {
            CheckedCaptureStagePayload::Empty => None,
            CheckedCaptureStagePayload::Values { row, .. } => Some(row),
        }
    }

    pub(super) fn validate(
        &self,
        session: &PersistentSession,
        ticket: &CheckedCaptureTicket,
    ) -> Result<(), SessionError> {
        if !Arc::ptr_eq(&self.execution, ticket.execution()) {
            return Err(SessionError::StaleStagedDeclaration);
        }
        if let CheckedCaptureStagePayload::Values { staged, .. } = &self.payload {
            session.validate_staged_value_interface(staged)?;
        }
        Ok(())
    }

    pub(super) fn commit(self, session: &mut PersistentSession) {
        if let CheckedCaptureStagePayload::Values { staged, .. } = self.payload {
            session.commit_staged_value_interface(staged);
        }
    }
}

enum CapturedCheckedValuePayload {
    Empty,
    Values {
        stage: CheckedCaptureStage,
        values: Vec<CapturedCheckedValue>,
    },
}

impl CapturedCheckedValueSet {
    pub(crate) fn provenance(&self) -> &Arc<ProgramProvenance> {
        &self.provenance
    }

    pub(crate) fn row(
        &self,
    ) -> Option<&Arc<tidepool_toolchain::checked_cell::CheckedValueArtifact>> {
        match &self.payload {
            CapturedCheckedValuePayload::Empty => None,
            CapturedCheckedValuePayload::Values { stage, .. } => stage.row(),
        }
    }

    pub(crate) fn values(&self) -> &[CapturedCheckedValue] {
        match &self.payload {
            CapturedCheckedValuePayload::Empty => &[],
            CapturedCheckedValuePayload::Values { values, .. } => values,
        }
    }
}

pub(crate) struct CapturedCheckedValue {
    entry: BindingEntry,
    binding_lease: Arc<BindingLease>,
    custody: RootCustody,
}

impl CapturedCheckedValue {
    pub(crate) fn defining_scope(&self) -> ScopeId {
        self.entry.scope
    }
    pub(crate) fn binding_lease(&self) -> &Arc<BindingLease> {
        &self.binding_lease
    }
    pub(crate) fn name(&self) -> &str {
        &self.entry.name.0
    }
    pub(crate) fn id(&self) -> SessionVarId {
        self.entry.id
    }
    pub(crate) fn identity(&self) -> &SymbolIdentity {
        &self.entry.value.identity
    }
    pub(crate) fn generation(&self) -> Generation {
        self.entry.module.gen()
    }
    pub(crate) fn handle(&self) -> PreparedHandle {
        self.entry.value.handle
    }
}

pub(super) struct PreparedCapturedCheckedValues {
    payload: PreparedCapturedCheckedPayload,
}

static_assertions::assert_not_impl_any!(PreparedCapturedCheckedValues: Clone, Copy);

enum PreparedCapturedCheckedPayload {
    Empty,
    Values {
        bindings: super::persistent::PreparedCheckedBindings,
        custody: Vec<RootCustody>,
    },
}

impl CapturedCheckedValueSet {
    pub(super) fn prepare_commit(
        self,
        session: &mut PersistentSession,
        ticket: &CheckedCaptureTicket,
    ) -> Result<PreparedCapturedCheckedValues, SessionError> {
        match self.payload {
            CapturedCheckedValuePayload::Empty => Ok(PreparedCapturedCheckedValues {
                payload: PreparedCapturedCheckedPayload::Empty,
            }),
            CapturedCheckedValuePayload::Values { stage, values } => {
                let (entries, custody): (Vec<_>, Vec<_>) = values
                    .into_iter()
                    .map(|value| (value.entry, value.custody))
                    .unzip();
                let bindings = session.prepare_checked_private_values_in(
                    ticket,
                    entries,
                    stage,
                    self.provenance,
                )?;
                Ok(PreparedCapturedCheckedValues {
                    payload: PreparedCapturedCheckedPayload::Values { bindings, custody },
                })
            }
        }
    }
}

impl PreparedCapturedCheckedValues {
    pub(super) fn commit(self, session: &mut PersistentSession) {
        if let PreparedCapturedCheckedPayload::Values {
            bindings,
            mut custody,
        } = self.payload
        {
            session.commit_checked_private_values_in(bindings);
            for root in &mut custody {
                root.handle.take();
            }
        }
    }
}

/// Classification issued by the checked item. Only an executable step holds
/// an image request, which becomes an image result before checkout.
pub enum CheckedStep<Images = CheckedImageRequest> {
    Declaration,
    PureDiscard,
    Executable(Images),
}

enum PreparedExecutionPurpose<'a> {
    Authored {
        ticket: Option<RunningCheckedTicket>,
        images: Option<&'a NativeImageBundle>,
    },
    HostActivationPreview {
        lease: Arc<super::RuntimeLexicalScopeLease>,
        images: &'a NativeImageBundle,
    },
}

enum TurnInstallationAdmission<'a> {
    Compilation,
    ActivationPreviewFresh(&'a RuntimeActivationPreviewAdmission),
    ActivationPreviewSpent(&'a SpentActivationPreview),
}

enum TurnImageAcquisition<'a> {
    Compile,
    Ready { bundle: &'a NativeImageBundle },
}

/// Refuse generic installation of activation-preview code.
///
/// Preview code installs only through its sealed original-A/target-B
/// admission. This owner runs before any installation plan so the refusal
/// precedes every other refusal for that purpose.
fn refuse_generic_activation_preview_install(
    certification: Option<&super::turn::TurnCertification>,
) -> Result<(), ResidentError> {
    if certification.is_some_and(|certification| {
        matches!(certification.purpose(), TurnPurpose::ActivationPreview(_))
    }) {
        return Err(SessionError::SourceAdmission(super::SourceAdmissionError::Unqualified).into());
    }
    Ok(())
}

fn checked_turn_plan(
    certification: &Option<super::turn::TurnCertification>,
    prepared: &PreparedProgram,
    table: &DataConTable,
    mode: &PreparedTurnMode<'_>,
) -> Result<Option<PreparedCheckedTurn>, ResidentError> {
    let Some(certification) = certification else {
        return Ok(None);
    };
    if certification.checked_activation_preview().is_some() {
        return Err(ResidentError::UnsupportedCheckedTurn);
    }
    certification
        .validate_checked_table(table)
        .map_err(SessionError::Compile)?;
    let (generation, binders) = match mode {
        PreparedTurnMode::Value(_) => (
            certification
                .checked_execution()
                .and_then(|execution| execution.generation()),
            &[][..],
        ),
        PreparedTurnMode::Binding {
            binder, generation, ..
        } => (Some(generation.0), std::slice::from_ref(*binder)),
        PreparedTurnMode::Projected {
            binders,
            generation,
        } => (Some(generation.0), *binders),
    };
    certification
        .validate_checked_bind(prepared, generation, binders)
        .map_err(SessionError::Compile)?;
    let TurnPurpose::Execution { execution, prefix } = certification.purpose() else {
        return Ok(None);
    };
    Ok(Some(PreparedCheckedTurn {
        prefix: prefix.clone(),
        execution: execution.clone(),
    }))
}

fn binding_ids_of(mode: &PreparedTurnMode<'_>) -> Vec<SessionVarId> {
    match mode {
        PreparedTurnMode::Value(_) => Vec::new(),
        PreparedTurnMode::Binding { binder, .. } => vec![SessionVarId::from_extract(binder.var_id)],
        PreparedTurnMode::Projected { binders, .. } => binders
            .iter()
            .map(|binder| SessionVarId::from_extract(binder.var_id))
            .collect(),
    }
}

struct ParcelLibraryBinding {
    id: SessionVarId,
    module: SessionModule,
}

fn parcel_library_binding(identity: &SymbolIdentity) -> Option<ParcelLibraryBinding> {
    if identity.unit != HOME_UNIT {
        return None;
    }
    let module = SessionModule::from_module_name(&identity.module)?;
    if module.kind != tidepool_repr::SessionModuleKind::Lib {
        return None;
    }
    Some(ParcelLibraryBinding {
        id: SessionVarId::from_extract(session_var_id(&identity.module, &identity.occurrence)),
        module,
    })
}

fn is_checked_turn(code: &TurnCode<'_>) -> bool {
    code.certification
        .as_ref()
        .as_ref()
        .is_some_and(|certification| {
            !matches!(certification.purpose(), TurnPurpose::Ordinary { .. })
        })
}

fn refuse_checked_turn(code: &TurnCode<'_>) -> Result<(), ResidentError> {
    if is_checked_turn(code) {
        return Err(ResidentError::UnsupportedCheckedTurn);
    }
    Ok(())
}

impl PreparedCheckedTurn {
    fn start(
        self,
        session: &PersistentSession,
        scope: ScopeId,
    ) -> Result<RunningCheckedTicket, SessionError> {
        self.prefix.start(session, scope, self.execution)
    }
}

/// One exact code/certification pair admitted in an explicit live scope.
/// Dynamic provenance borrows this selection; native preparation consumes it.
struct AdmittedTurnCode<'a> {
    code: TurnCode<'a>,
    scope: ScopeId,
    resolved: NativeTurnAdmission,
}

enum NativeTurnAdmission {
    Portable,
    Native(super::persistent::ResolvedNativeTurn),
    Closed {
        plan: Arc<super::prepared::ClosedInstantiationPlan>,
        origin: CapturedSourceOrigin,
    },
}

/// Fallible compiler/display composition completed before native installation.
/// The owner reference couples metadata to code; it conveys no runtime source.
struct PreparedProgramProvenance {
    code_owner: Arc<std::sync::OnceLock<CompiledProvenancePlan>>,
    metadata: Arc<ProgramProvenance>,
}

/// Installation retains input metadata and certification through execution and
/// publication; moving the native image does not release that custody.
struct InstalledAdmittedTurn<'a> {
    program: ProgramId,
    source_keys: tidepool_codegen::binding_table::SourceScopeAdmission,
    provenance: Arc<ProgramProvenance>,
    _inputs: (
        std::borrow::Cow<'a, DataConTable>,
        std::borrow::Cow<'a, [YieldSite]>,
        std::borrow::Cow<'a, Option<super::turn::TurnCertification>>,
    ),
}

/// The `Send` projection of one prepared run that crosses the eval thread:
/// handles are ids, the observed value is an owned tree.
pub(crate) enum PreparedRun {
    Done {
        handle: PreparedHandle,
        value: Option<HaskellValue>,
    },
    /// A projected tuple split into one retained handle per binder.
    Projected { fields: Vec<PreparedHandle> },
    /// The turn requested a typed effect: its continuation is parked under
    /// `id` in the machine's ledger and `request` is the observed request,
    /// ready for the host to route.
    Suspended {
        id: ContinuationId,
        request: HaskellValue,
        context: Arc<super::prepared::PreparedRequestDeclaration>,
    },
    Deferred {
        id: ContinuationId,
        request: HaskellValue,
        context: Arc<super::prepared::PreparedRequestDeclaration>,
        work: DeferredEffect,
    },
}

/// The hole a suspension of a turn run in `mode` mints, carrying its
/// completion obligation forward across resumes.
fn hole_seed_of(
    mode: &PreparedTurnMode<'_>,
    lexical_scope: ScopeId,
    checked: HoleCheckedAuthority,
) -> HoleSeed {
    let obligation = match mode {
        PreparedTurnMode::Value(observation) => HoleObligation::Plain(*observation),
        PreparedTurnMode::Binding { binder, generation } => HoleObligation::Binding {
            binder: (*binder).clone(),
            generation: *generation,
        },
        PreparedTurnMode::Projected {
            binders,
            generation,
        } => HoleObligation::ProjectedBinding {
            binders: binders.to_vec(),
            generation: *generation,
        },
    };
    HoleSeed {
        lexical_scope,
        obligation,
        checked,
    }
}

/// The eval-thread preparation plan for a turn run in `mode`.
fn settle_plan_of(mode: &PreparedTurnMode<'_>) -> SettlePlan {
    match mode {
        PreparedTurnMode::Value(ResultObservation::Discard) => SettlePlan::Discard,
        PreparedTurnMode::Value(ResultObservation::Presentation) => SettlePlan::Observe,
        PreparedTurnMode::Value(ResultObservation::Protocol) => SettlePlan::Protocol,
        PreparedTurnMode::Binding { binder, .. } => SettlePlan::Bind(binder.tier),
        PreparedTurnMode::Projected { binders, .. } => {
            SettlePlan::Project(binders.iter().map(|binder| binder.tier).collect())
        }
    }
}

/// What the eval thread does with a completed prepared value. Tier-0 data is deep-forced
/// (a forcing observation) before it is tenured; a Tier-1 closure is tenured
/// as-is, since a function cannot be observed without applying it.
#[derive(Clone)]
pub(crate) enum SettlePlan {
    Discard,
    /// Observe the value and return it as the turn's result.
    Observe,
    /// Materialize a complete internal protocol value for typed decoding.
    Protocol,
    /// One binder at this tier.
    Bind(ValueTier),
    /// A projected tuple: one binder per field, each at its tier.
    Project(Vec<ValueTier>),
}

/// How deep [`render_retained_layer`] recurses into nested constructors
/// before cutting with `…`, independent of the byte budget -- bounds
/// the walk against a deeply nested value even when each layer prints short.
const RETAINED_PREVIEW_MAX_DEPTH: usize = 8;

/// The note [`truncate_preview_at_line`] appends after a cut: it names the
/// budget, so a reader never mistakes a cut preview for the whole value, and
/// says where the rest is. A preview within budget carries no note.
fn preview_truncated_note(budget: usize) -> String {
    let budget = if budget.is_multiple_of(1024) {
        format!("{} KiB", budget / 1024)
    } else {
        format!("{budget}-byte")
    };
    format!(
        "\n[reply exceeds the {budget} notice budget; preview truncated. \
         `pollResponse` on the retained `Response` has the complete value.]"
    )
}

/// Append `text` to `out`, spending it from `budget` one byte at a time; once
/// `budget` reaches zero the remainder is dropped and `…` is appended in its
/// place (once -- repeated calls after exhaustion append nothing further).
/// This is only the walk's OWN safety valve against runaway work; the
/// caller-facing budget is enforced once more, at a line boundary, by
/// [`truncate_preview_at_line`].
fn push_bounded(out: &mut String, text: &str, budget: &mut usize) {
    if *budget == 0 {
        return;
    }
    if text.len() <= *budget {
        out.push_str(text);
        *budget -= text.len();
    } else {
        let mut cut = *budget;
        while cut > 0 && !text.is_char_boundary(cut) {
            cut -= 1;
        }
        out.push_str(&text[..cut]);
        out.push('…');
        *budget = 0;
    }
}

/// Enforce a byte budget including the omission notice. Reserve the notice
/// first, then prefer a whole-line prefix and otherwise a UTF-8 boundary.
/// Small budgets use a compact notice, or `~` when even that does not fit;
/// a zero-byte budget cannot carry either content or an omission notice.
///
/// The one truncation implementation for a settlement notice's reply
/// preview, whichever side rendered the untruncated text: this session's own
/// non-forcing retained-heap walk, or a preview the replying Haskell program
/// rendered itself (`Tidepool.Agent.Reply.Internal.reply`) and carried
/// across the boundary untruncated.
pub fn truncate_preview_at_line(text: String, budget: usize) -> String {
    if text.len() <= budget {
        return text;
    }
    let note = preview_truncated_note(budget);
    let note = if note.len() <= budget {
        note.as_str()
    } else if budget >= "[reply omitted; pollResponse]".len() {
        "[reply omitted; pollResponse]"
    } else if budget >= "[omitted]".len() {
        "[omitted]"
    } else if budget > 0 {
        "~"
    } else {
        ""
    };
    let mut cut = budget - note.len();
    while cut > 0 && !text.is_char_boundary(cut) {
        cut -= 1;
    }
    cut = text[..cut].rfind('\n').unwrap_or(cut);
    let mut truncated = text[..cut].to_string();
    truncated.push_str(note);
    truncated
}

/// How many list elements [`render_char_list_string`] decodes before
/// stopping regardless of budget -- a runaway spine (a lazily unfolding
/// infinite list, say) must not walk forever even under a generous budget.
const RETAINED_PREVIEW_MAX_LIST_ELEMENTS: usize = 4096;

/// One layer of [`ResidentSession::render_retained_preview`]'s walk: read
/// `handle`'s constructor through [`super::prepared::PreparedEngine::inspect_retained`]
/// and append its rendering to `out`. Every field handle this call mints is
/// released before it returns, whether or not the field was itself entered.
fn render_retained_layer(
    engine: &mut super::prepared::PreparedEngine,
    table: &DataConTable,
    handle: ValueHandle,
    depth: usize,
    budget: &mut usize,
    out: &mut String,
) {
    if *budget == 0 {
        return;
    }
    if depth > RETAINED_PREVIEW_MAX_DEPTH {
        push_bounded(out, "…", budget);
        return;
    }
    let PreparedOuter::Constructor { identity, fields } = match engine.inspect_retained(handle) {
        Ok(outer) => outer,
        Err(_) => {
            push_bounded(out, "…", budget);
            return;
        }
    };
    let name = table
        .get(identity)
        .map(|dc| dc.name.as_str())
        .unwrap_or("?")
        .to_string();
    // `String`/`[Char]` is the common "text" reply shape this walk can
    // actually read: unlike `Data.Text` (a packed byte array behind a
    // Constructor this walk cannot see into), a Haskell string is ordinary
    // cons cells over boxed `Char`s, so it prints as one quoted string
    // instead of a wall of nested `(: 'o' (: 'r' ...))`.
    if name == ":" && fields.len() == 2 {
        let [head, tail]: [_; 2] = match fields.try_into() {
            Ok(pair) => pair,
            Err(_) => {
                push_bounded(out, "?", budget);
                return;
            }
        };
        if is_char_element(engine, table, &head) {
            render_char_list_string(engine, table, head, tail, budget, out);
            return;
        }
        push_bounded(out, "(", budget);
        push_bounded(out, &name, budget);
        push_bounded(out, " ", budget);
        render_field(engine, table, head, depth + 1, budget, out);
        push_bounded(out, " ", budget);
        render_field(engine, table, tail, depth + 1, budget, out);
        push_bounded(out, ")", budget);
        return;
    }
    if fields.is_empty() {
        push_bounded(out, &name, budget);
        return;
    }
    // A boxed primitive literal (`I# 3`, `C# 'a'`, `W# 7`) prints as its bare
    // scalar: these are the common case in an ordinary reply value, and the
    // wrapper constructor name is noise a reader of the preview never wants.
    if let [PreparedResult::Scalar(word)] = fields.as_slice() {
        match name.as_str() {
            "I#" => {
                push_bounded(out, &(*word as i64).to_string(), budget);
                return;
            }
            "W#" => {
                push_bounded(out, &word.to_string(), budget);
                return;
            }
            "C#" => {
                push_bounded(out, &render_char_literal(*word), budget);
                return;
            }
            _ => {}
        }
    }
    push_bounded(out, "(", budget);
    push_bounded(out, &name, budget);
    for field in fields {
        push_bounded(out, " ", budget);
        if *budget == 0 {
            break;
        }
        render_field(engine, table, field, depth + 1, budget, out);
    }
    push_bounded(out, ")", budget);
}

/// Render one already-classified field: a scalar prints as its bare word, a
/// managed field recurses through [`render_retained_layer`] and releases the
/// fresh handle [`super::prepared::PreparedEngine::inspect_retained`] minted
/// for it once that recursion returns.
fn render_field(
    engine: &mut super::prepared::PreparedEngine,
    table: &DataConTable,
    field: PreparedResult,
    depth: usize,
    budget: &mut usize,
    out: &mut String,
) {
    match field {
        PreparedResult::Void => push_bounded(out, "()", budget),
        PreparedResult::Scalar(word) => push_bounded(out, &word.to_string(), budget),
        PreparedResult::Managed(field_handle) => {
            let raw = field_handle.raw();
            render_retained_layer(engine, table, raw, depth, budget, out);
            engine.release(field_handle);
        }
    }
}

fn render_char_literal(word: u64) -> String {
    char::from_u32(word as u32)
        .map(|c| format!("{c:?}"))
        .unwrap_or_else(|| word.to_string())
}

/// Whether `field` is a boxed `Char` (`C#`) -- a single peek at its
/// constructor, releasing anything that peek minted. Used only to decide
/// whether a cons cell opens a string; [`render_char_list_string`] repeats
/// the read for the elements it actually prints.
fn is_char_element(
    engine: &mut super::prepared::PreparedEngine,
    table: &DataConTable,
    field: &PreparedResult,
) -> bool {
    let PreparedResult::Managed(handle) = field else {
        return false;
    };
    match engine.inspect_retained(handle.raw()) {
        Ok(PreparedOuter::Constructor { identity, fields }) => {
            let is_char =
                fields.len() == 1 && table.get(identity).map(|dc| dc.name.as_str()) == Some("C#");
            for field in fields {
                if let PreparedResult::Managed(minted) = field {
                    engine.release(minted);
                }
            }
            is_char
        }
        Err(_) => false,
    }
}

/// Render a `:`-spine starting at `head`/`tail` (already known, by
/// [`is_char_element`], to open on a `Char`) as one quoted Haskell string.
/// Stops -- marking the cut with a trailing `…` inside the quotes -- at the
/// budget, [`RETAINED_PREVIEW_MAX_LIST_ELEMENTS`], the proper `[]` end, or
/// the first element that turns out not to be a `Char` after all (a
/// heterogeneous or partially-forced list this walk does not force to
/// check). Every handle this walk mints along the spine is released.
fn render_char_list_string(
    engine: &mut super::prepared::PreparedEngine,
    table: &DataConTable,
    head: PreparedResult,
    mut tail: PreparedResult,
    budget: &mut usize,
    out: &mut String,
) {
    push_bounded(out, "\"", budget);
    let mut next_head = Some(head);
    let mut count = 0usize;
    loop {
        let Some(PreparedResult::Managed(handle)) = next_head.take() else {
            break;
        };
        let stop = match engine.inspect_retained(handle.raw()) {
            Ok(PreparedOuter::Constructor { identity, fields }) => {
                let is_char = table.get(identity).map(|dc| dc.name.as_str()) == Some("C#");
                let mut stop = !is_char;
                if let [PreparedResult::Scalar(word)] = fields.as_slice() {
                    if is_char {
                        match char::from_u32(*word as u32) {
                            Some('"') => push_bounded(out, "\\\"", budget),
                            Some('\\') => push_bounded(out, "\\\\", budget),
                            Some(c) => push_bounded(out, &c.to_string(), budget),
                            None => stop = true,
                        }
                    }
                } else {
                    stop = true;
                }
                engine.release(handle);
                stop
            }
            Err(_) => {
                engine.release(handle);
                true
            }
        };
        count += 1;
        if stop || *budget == 0 || count >= RETAINED_PREVIEW_MAX_LIST_ELEMENTS {
            // The element itself is already released either way; `tail`
            // (still unread on every path here) is released below.
            if count >= RETAINED_PREVIEW_MAX_LIST_ELEMENTS || *budget == 0 {
                push_bounded(out, "…", budget);
            }
            if let PreparedResult::Managed(tail_handle) = tail {
                engine.release(tail_handle);
            }
            break;
        }
        let PreparedResult::Managed(tail_handle) = tail else {
            break;
        };
        match engine.inspect_retained(tail_handle.raw()) {
            Ok(PreparedOuter::Constructor {
                identity: tail_identity,
                fields: tail_fields,
            }) => {
                let tail_name = table
                    .get(tail_identity)
                    .map(|dc| dc.name.as_str())
                    .unwrap_or("?");
                engine.release(tail_handle);
                if let (":", Ok([head, rest])) = (tail_name, <[_; 2]>::try_from(tail_fields)) {
                    next_head = Some(head);
                    tail = rest;
                } else {
                    // The proper `[]` end, or anything else: either way the
                    // spine ends here.
                    break;
                }
            }
            Err(_) => {
                engine.release(tail_handle);
                break;
            }
        }
    }
    push_bounded(out, "\"", budget);
}

/// Run `program`'s settled scaffold on the eval thread and finish it there:
/// a completed value is prepared under `plan`, a suspension is parked under
/// `park`. The invocation's resource-scope cancellation flag governs the run and any forcing
/// observation.
#[allow(clippy::too_many_arguments)]
fn settle_prepared<H: DispatchEffect<O>, O>(
    engine: &mut super::prepared::PreparedEngine,
    program: ProgramId,
    realm: RealmId,
    argument: Option<PreparedHandle>,
    plan: SettlePlan,
    park: ParkPolicy,
    table: &DataConTable,
    handlers: &mut H,
    captured: &O,
) -> Result<PreparedRun, PreparedRuntimeError> {
    let settlement = match argument {
        Some(handle) => engine.run_settled_with_inputs(
            program,
            realm,
            &[tidepool_codegen::prepared_program::PreparedInput::Managed(
                handle,
            )],
        )?,
        None => engine.run_settled(program, realm)?,
    };
    finish_prepared(
        engine, program, realm, plan, park, table, handlers, captured, settlement,
    )
}

/// Apply a rooted `Int -> Eff effects a` closure to `argument` through the shared
/// `__applyEntry` scaffold root instead of a turn's own settled scaffold, and
/// finish the settled layer through [`finish_prepared`] — the prepared-route
/// arm of [`ResidentSession::run_rooted_entry_borrowed`]. `entry` is a bare
/// machine handle; BORROWED throughout (never released on any path,
/// success or failure).
#[allow(clippy::too_many_arguments)]
fn settle_rooted_entry<H: DispatchEffect<O>, O>(
    engine: &mut super::prepared::PreparedEngine,
    entry: ValueHandle,
    argument: i64,
    realm: RealmId,
    observation: ResultObservation,
    park: ParkPolicy,
    table: &DataConTable,
    handlers: &mut H,
    captured: &O,
) -> Result<(ProgramId, PreparedRun), PreparedRuntimeError> {
    let f = engine
        .prepared_handle_of(entry)
        .ok_or(PreparedRuntimeError::UnknownHandle)?;
    let (program, settlement) = engine.run_rooted_entry(f, argument, realm)?;
    let run = finish_prepared(
        engine,
        program,
        realm,
        settle_plan_of(&PreparedTurnMode::Value(observation)),
        park,
        table,
        handlers,
        captured,
        settlement,
    )?;
    Ok((program, run))
}

/// [`settle_rooted_entry`], but applying one rooted value to another through
/// `__applyValue` — the prepared-route arm of
/// [`ResidentSession::run_rooted_application`]. Both handles are BORROWED.
#[allow(clippy::too_many_arguments)]
fn settle_rooted_application<H: DispatchEffect<O>, O>(
    engine: &mut super::prepared::PreparedEngine,
    function: ValueHandle,
    argument: ValueHandle,
    realm: RealmId,
    park: ParkPolicy,
    table: &DataConTable,
    handlers: &mut H,
    captured: &O,
) -> Result<(ProgramId, PreparedRun), PreparedRuntimeError> {
    let f = engine
        .prepared_handle_of(function)
        .ok_or(PreparedRuntimeError::UnknownHandle)?;
    let x = engine
        .prepared_handle_of(argument)
        .ok_or(PreparedRuntimeError::UnknownHandle)?;
    let (program, settlement) = engine.run_rooted_application(f, x, realm)?;
    let run = finish_prepared(
        engine,
        program,
        realm,
        SettlePlan::Observe,
        park,
        table,
        handlers,
        captured,
        settlement,
    )?;
    Ok((program, run))
}

/// The one completion routine for a settled layer, whichever entry produced
/// it (the initial scaffold or a resume): a completed value is prepared per
/// binder tier; a suspension is parked with the run's policy, then offered to
/// the session's handler stack. A handler that claims the request answers the parked frame through
/// the host-answer path and the resumed layer is finished here in turn; a
/// request no handler claims is reported parked.
#[allow(clippy::too_many_arguments)]
pub(crate) fn finish_prepared<H: DispatchEffect<O>, O>(
    engine: &mut super::prepared::PreparedEngine,
    mut program: ProgramId,
    mut realm: RealmId,
    plan: SettlePlan,
    park: ParkPolicy,
    table: &DataConTable,
    handlers: &mut H,
    captured: &O,
    mut settlement: PreparedSettlement,
) -> Result<PreparedRun, PreparedRuntimeError> {
    let handle = loop {
        let (request, continuation) = match settlement {
            PreparedSettlement::Done { value } => break value,
            PreparedSettlement::Suspended {
                request,
                continuation,
            } => (request, continuation),
        };
        let parked = engine.park_suspension(program, realm, park, request, continuation, table)?;
        // `SuspendAll` parks without consulting handlers; `HandleOrError`
        // never reaches here (`park_suspension` refuses it). The handler
        // stack sees the observed request, the run's principal and the
        // session's output sink.
        let dispatch = if park.effect_policy == EffectRunPolicy::SuspendAll {
            EffectDispatch::Unhandled
        } else {
            let cx = EffectContext::with_principal(table, park.principal, captured);
            match handlers.prepare_dispatch(&parked.request, &cx) {
                Ok(response) => response,
                Err(error) => {
                    let constructor = request_constructor(&parked.request, table);
                    // The frame cannot be re-entered by anyone else: release it.
                    if let Err(abort_error) = engine.abort_parked(parked.id) {
                        tracing::warn!(
                            ?abort_error,
                            id = ?parked.id,
                            "failed to abort parked frame after handler error"
                        );
                    }
                    return Err(PreparedRuntimeError::Handler {
                        constructor,
                        detail: error.to_string(),
                    });
                }
            }
        };
        let response = match dispatch {
            EffectDispatch::Unhandled => {
                return Ok(PreparedRun::Suspended {
                    id: parked.id,
                    request: parked.request,
                    context: parked.context,
                });
            }
            EffectDispatch::Immediate(response) => response,
            EffectDispatch::Deferred(work) => {
                return Ok(PreparedRun::Deferred {
                    id: parked.id,
                    request: parked.request,
                    context: parked.context,
                    work,
                });
            }
        };
        let resumed = match engine.resume_with_structural_answer(parked.id, &response, table) {
            Ok(resumed) => resumed,
            Err(error) => {
                // A refusal before the take leaves the frame parked; a
                // handled request has no other owner, so drop it here rather
                // than leak it. A failure after the take already consumed it.
                if let Err(abort_error) = engine.abort_parked(parked.id) {
                    tracing::warn!(
                        ?abort_error,
                        id = ?parked.id,
                        "failed to abort parked frame after resume refusal"
                    );
                }
                return Err(error);
            }
        };
        program = resumed.runner;
        realm = resumed.realm;
        settlement = resumed.settlement;
    };
    match plan {
        SettlePlan::Discard => Ok(PreparedRun::Done {
            handle,
            value: None,
        }),
        // Transient entries materialize their result under a bounded observation
        // budget. Cuts use the oversize sentinel without invalidating completed
        // effects; persistent bindings use Bind or Project below.
        SettlePlan::Observe => match engine.observe_bounded(program, handle) {
            Ok(value) => Ok(PreparedRun::Done {
                handle,
                value: Some(value),
            }),
            Err(error) => {
                engine.release(handle);
                Err(error)
            }
        },
        SettlePlan::Protocol => match engine.observe_protocol(program, handle) {
            Ok(value) => Ok(PreparedRun::Done {
                handle,
                value: Some(value),
            }),
            Err(error) => {
                engine.release(handle);
                Err(error)
            }
        },
        // Exhausting the observation budget does not invalidate a retained
        // binding or its completed effects. Keep the handle and report the cut.
        SettlePlan::Bind(ValueTier::ForceData) => match engine.observe(program, handle) {
            Ok(value) => Ok(PreparedRun::Done {
                handle,
                value: Some(value),
            }),
            Err(error) if error.failure_facts().fallback().is_observation_budget() => {
                Ok(PreparedRun::Done {
                    handle,
                    value: Some(HaskellValue::Con(
                        tidepool_codegen::observation::OVERSIZE_SENTINEL,
                        Vec::new(),
                    )),
                })
            }
            Err(error) => {
                engine.release(handle);
                Err(error)
            }
        },
        SettlePlan::Bind(ValueTier::RetainOpaque) => Ok(PreparedRun::Done {
            handle,
            value: Some(HaskellValue::Con(
                tidepool_codegen::observation::CLOSURE_SENTINEL,
                Vec::new(),
            )),
        }),
        SettlePlan::Project(tiers) => {
            let fields = engine.fields(handle, realm, tiers.len());
            engine.release(handle);
            let fields = fields?;
            for (index, (field, tier)) in fields.iter().zip(&tiers).enumerate() {
                if *tier != ValueTier::ForceData {
                    continue;
                }
                // This lane discards the observed value outright — it forces
                // and checks for an error. An exhausted budget is tolerated
                // for the same reason as the whole-value bind above: each
                // field stays retained and is a sound binding.
                match engine.observe(program, *field) {
                    Ok(_) => {}
                    Err(error) if error.failure_facts().fallback().is_observation_budget() => {}
                    Err(error) => {
                        engine.release(*field);
                        // The failing field is released; release the rest.
                        engine.release_all(
                            fields
                                .iter()
                                .enumerate()
                                .filter(|(other, _)| *other != index)
                                .map(|(_, field)| *field),
                        );
                        return Err(error);
                    }
                }
            }
            Ok(PreparedRun::Projected { fields })
        }
    }
}

type ContinuationResourceOwner = Arc<dyn std::any::Any + Send + Sync>;

/// Exact native frame custody transferred from a private notebook owner.
/// Names are diagnostic; allocation, native id and actual realm authorize use.
pub struct NotebookContinuationCleanup {
    stamp: super::OwnerStamp,
    session: tidepool_repr::SessionId,
    name: String,
    id: ContinuationId,
    realm: RealmId,
}

/// Observed terminal retirement. A checked prefix excludes the unfinished
/// terminal item and records its unrun suffix without claiming native return.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TerminalTransferCompletion {
    CheckedPrefix {
        terminal_item: usize,
        unrun_suffix: usize,
    },
    Unchecked,
}

struct ParkedContinuation {
    name: String,
    id: ContinuationId,
    request_context: Arc<super::prepared::PreparedRequestDeclaration>,
    provenance: Arc<ProgramProvenance>,
    seed: HoleSeed,
    // The native frame owns this lease until exact retirement or machine loss.
    resource_owners: Vec<ContinuationResourceOwner>,
}

/// Metadata authenticated for the actual live frame's compiler-issued site.
struct AuthenticatedParkedSite<'a> {
    site: u64,
    metadata: &'a YieldSite,
    interfaces: &'a AuthenticatedInputContext,
    original_sources: &'a NativeSourceCustody,
}

impl AuthenticatedParkedSite<'_> {
    fn canonical_input(
        &self,
        input: usize,
    ) -> Result<&tidepool_toolchain::checked_cell::CanonicalInputTypeWitness, ResidentError> {
        if self.metadata.input_type_witnesses.len() != self.metadata.inputs.len() {
            return Err(ResidentError::InvalidActivationInput {
                site: self.site,
                reason: ActivationInputRefusal::WitnessArity {
                    inputs: self.metadata.inputs.len(),
                    witnesses: self.metadata.input_type_witnesses.len(),
                },
            });
        }
        self.metadata
            .input_type_witnesses
            .get(input)
            .and_then(Option::as_ref)
            .ok_or(ResidentError::MissingActivationInputWitness { site: self.site })
    }

    fn singleton_input(
        &self,
    ) -> Result<&tidepool_toolchain::checked_cell::CanonicalInputTypeWitness, ResidentError> {
        if self.metadata.inputs.len() != 1 {
            return Err(ResidentError::InvalidActivationInput {
                site: self.site,
                reason: ActivationInputRefusal::InputArity {
                    actual: self.metadata.inputs.len(),
                },
            });
        }
        self.canonical_input(0)
    }
}

/// A resident JIT session: one long-lived [`PreparedEngine`] whose heap and
/// effect state persist across turns.
///
/// Generic over the effect handler stack `H` and the output sink `O` so it
/// stays below the server crate that owns the concrete buffer, exactly like
/// [`super::PreparedEngine`]. The registry (`exomonad-harness`) instantiates
/// `Slot<ResidentSession<H, O>>`.
pub struct ResidentSession<H, O> {
    /// The shared persistent session state (machine + accumulated table + the two
    /// stores). The harness does not (yet) accumulate declarations or value bindings —
    /// they sit empty here until enabled — but the machine lifecycle + table
    /// merge + fragment-run primitives all live in the session state, shared with the
    /// repl's resident session.
    state: PersistentSession,
    /// The effect handler stack, borrowed by each turn's eval thread.
    handlers: H,
    /// The console-output buffer turns write into.
    captured: O,
    /// Monotonic continuation-id counter (prefix `scont` for the resident
    /// surface).
    cont_id_issuer: MonotonicIdIssuer,
    /// The parked holes and their resource leases, insertion-ordered. The
    /// machine's continuation
    /// registry is the ground truth; these are the string identities callers
    /// resume/abort against (atomic validate-before-consume). Top = last.
    parked: Vec<ParkedContinuation>,
    continuation_resource_owners: Vec<ContinuationResourceOwner>,
    continuation_observer: Option<Arc<dyn Fn(ResidentContinuationEvent) + Send + Sync>>,
    #[cfg(test)]
    terminal_retirement_observer: Option<Box<dyn FnOnce() + Send>>,
    /// Private request carriers remain rooted for closures that captured them,
    /// but never become ordinary unqualified workbench vocabulary.
    hidden_host_bindings: HashMap<SessionVarId, HiddenHostBinding>,
    /// At most one exact source contract per fixed host kind. Outstanding
    /// instances retain their superseded prototype through their admission.
    host_binding_prototypes: Vec<Arc<HostBindingPrototype>>,
    /// The resource and lexical scopes for the next session entry. Callers
    /// sharing a machine replace this atomically at checkout boundaries.
    run_context: SessionRunContext,
    /// Deferred releases produced when an affine handle is dropped away from a
    /// machine checkout. The next mutable session entry settles them.
    custody_cleanup: Arc<CustodyCleanup>,
    display_owners: Arc<ActivationDisplayOwners>,
}

/// Restricted checkout access to retained resource obligations. This access
/// neither selects actor execution nor admits authored work.
pub struct ResidentSessionCleanup<'a, H, O>
where
    H: DispatchEffect<O> + Send,
    O: OutputSink + Sync,
{
    session: &'a mut ResidentSession<H, O>,
    stamp: super::OwnerStamp,
}

impl<H, O> ResidentSessionCleanup<'_, H, O>
where
    H: DispatchEffect<O> + Send,
    O: OutputSink + Sync,
{
    pub fn retire_checkpoint_scope(
        &mut self,
        disposal: &mut super::RuntimeScopeDisposal,
    ) -> Result<super::ScopeRetirement, SessionError> {
        if !self.stamp.same_identity(disposal.owner_stamp()) {
            return Err(SessionError::StaleStagedDeclaration);
        }
        self.session.state.retire_checkpoint_scope(disposal)
    }

    /// Refusal leaves the original affine lease owned by the caller.
    pub fn retire_private_host_binding_lease(
        &mut self,
        execution: &super::PrivateExecutionAdmission,
        lease: &mut PrivateHostBindingLease,
    ) -> Result<(), ResidentError> {
        if !self.stamp.same_identity(&execution.owner_stamp())
            || !self.stamp.same_identity(lease.owner_stamp())
            || !std::ptr::eq(lease.execution.as_ptr(), execution)
        {
            return Err(ResidentError::CleanupOwnerMismatch);
        }
        self.session.retire_private_host_binding_lease(lease)
    }
}

impl<H, O> Drop for ResidentSessionCleanup<'_, H, O>
where
    H: DispatchEffect<O> + Send,
    O: OutputSink + Sync,
{
    fn drop(&mut self) {
        // Closure-local resource owners and locks have left scope before this
        // final reap, including when the operation unwinds.
        self.session.settle_dropped_custody();
    }
}

impl<H, O> ResidentSession<H, O>
where
    H: DispatchEffect<O> + Send,
    // `Sync` so the per-turn eval thread can borrow the shared sink (every
    // real sink is `Arc`-backed and already `Sync`; the `OutputSink` trait
    // itself only requires `Clone + Send`).
    O: OutputSink + Sync,
{
    pub fn with_cleanup_owner<R>(
        &mut self,
        expected_session: super::SessionId,
        stamp: &super::OwnerStamp,
        operation: impl FnOnce(&mut ResidentSessionCleanup<'_, H, O>) -> R,
    ) -> Result<R, ResidentError> {
        if (self.state.has_lib() && self.state.lib().session_id() != expected_session)
            || !stamp.matches(self.state.admission_owner())
        {
            return Err(ResidentError::CleanupOwnerMismatch);
        }
        self.settle_dropped_custody();
        let mut cleanup = ResidentSessionCleanup {
            session: self,
            stamp: stamp.clone(),
        };
        Ok(operation(&mut cleanup))
    }

    /// Scope every native call made by `action` to this invocation's flag.
    /// Resource retirement remains independently active. Restore the previous
    /// selection even if `action` unwinds; no cancellation flag is reset.
    pub fn with_invocation_cancel<R>(
        &mut self,
        cancel: Arc<AtomicBool>,
        action: impl FnOnce(&mut Self) -> R,
    ) -> R {
        let previous = self.state.replace_invocation_cancel(Some(cancel));
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| action(self)));
        self.state.replace_invocation_cancel(previous);
        match result {
            Ok(result) => result,
            Err(panic) => std::panic::resume_unwind(panic),
        }
    }

    /// Select one invocation's cumulative native CPU allowance. The allowance
    /// survives native entry and resume boundaries; this scope only selects it.
    /// Restore the previous selection on normal return and unwind.
    pub fn with_invocation_cpu_budget<R>(
        &mut self,
        budget: Arc<tidepool_codegen::execution_cpu::ExecutionCpuBudget>,
        action: impl FnOnce(&mut Self) -> R,
    ) -> R {
        let previous = self.state.replace_invocation_cpu_budget(Some(budget));
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| action(self)));
        self.state.replace_invocation_cpu_budget(previous);
        match result {
            Ok(result) => result,
            Err(panic) => std::panic::resume_unwind(panic),
        }
    }

    pub fn materialize_facade(
        &self,
        surface: &super::ExactExportSurface,
        view: &super::SessionCompileView,
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
    ) -> Result<super::MaterializedFacade, super::ExactFacadeError> {
        self.state.materialize_facade(surface, view, settlement)
    }
    pub fn select_facade_exact_exports(
        &self,
        facade: &super::MaterializedFacade,
        selected: &[tidepool_toolchain::declaration_join::ExportIdentity],
        includes: &[PathBuf],
        root: &Path,
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
    ) -> Result<Option<super::MaterializedFacade>, super::ExactFacadeError> {
        self.state.select_facade_exact_exports(
            self.run_context().lexical_scope,
            facade,
            selected,
            includes,
            root,
            settlement,
        )
    }

    /// Claim an actual source mutation before its first affine reservation.
    pub fn admit_source_mutation(&mut self, scope: ScopeId) -> Result<(), ResidentError> {
        self.state
            .admit_source_work_in(scope)
            .map_err(SessionError::from)?;
        Ok(())
    }

    /// Own the exact source lease and all lower claims through physical END.
    pub fn with_source_compiler_transaction<T>(
        &mut self,
        source: Arc<super::RuntimeOriginalSource>,
        workload: tidepool_toolchain::artifacts::CompileWorkload,
        cancellation: crate::CompilerTransactionCancellation,
        supplemental_hook: Option<super::SourceAdmissionHook>,
        close_sink: impl FnOnce(crate::CompilerTransactionClose),
        action: impl FnOnce(&mut Self, &mut dyn FnMut(crate::CompilerTransactionClose)) -> T,
    ) -> Result<crate::CompilerTransactionSettled<T>, super::SourceAdmissionError> {
        super::source_admission::run_source_compiler_transaction(
            source,
            None,
            workload,
            cancellation,
            supplemental_hook,
            close_sink,
            |context, report| {
                let previous = self.state.source_transaction.replace(context);
                let result =
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| action(self, report)));
                self.state.source_transaction = previous;
                match result {
                    Ok(value) => value,
                    Err(panic) => std::panic::resume_unwind(panic),
                }
            },
        )
    }

    /// Observe the interpreters installed on this exact machine. The caller
    /// holds the session checkout; this does not dispatch an effect or grant
    /// authority over any handler-owned resource.
    #[must_use]
    pub fn handlers(&self) -> &H {
        &self.handlers
    }

    /// Build a resident session with no live machine yet. Construction cannot
    /// fail or compile a seed program. The machine comes up on the first real
    /// turn ([`Self::run_with_sites`]/[`Self::run_bind_with_sites`]/
    /// [`Self::run_child`]/[`Self::run_child_pure`]) when that turn's prepared
    /// program is installed.
    #[allow(clippy::too_many_arguments)]
    pub fn unbootstrapped(
        handlers: H,
        captured: O,
        nursery_size: usize,
        lib: Option<SessionLib>,
    ) -> Self {
        let state = PersistentSession::new(lib, nursery_size);
        Self::with_state(handlers, captured, state)
    }

    fn with_state(handlers: H, captured: O, state: PersistentSession) -> Self {
        let custody_cleanup = Arc::clone(&state.custody_cleanup);
        ResidentSession {
            state,
            handlers,
            captured,
            cont_id_issuer: MonotonicIdIssuer::new("scont"),
            parked: Vec::new(),
            #[cfg(test)]
            terminal_retirement_observer: None,
            continuation_resource_owners: Vec::new(),
            continuation_observer: None,
            hidden_host_bindings: HashMap::new(),
            host_binding_prototypes: Vec::new(),
            run_context: SessionRunContext::ROOT,
            custody_cleanup,
            display_owners: Arc::default(),
        }
    }

    #[cfg(test)]
    pub(crate) fn from_persistent_for_test(
        handlers: H,
        captured: O,
        state: PersistentSession,
    ) -> Self {
        Self::with_state(handlers, captured, state)
    }

    pub fn set_image_registry(&mut self, registry: Arc<ImageRegistry>) {
        self.state.set_image_registry(registry);
    }

    /// Select the composition root's owner index before installing programs.
    /// Existing provenance continues to retain its issuing run's index.
    pub fn set_activation_display_owners(&mut self, owners: Arc<ActivationDisplayOwners>) {
        self.display_owners = owners;
    }

    pub fn stage_published_source_originals_in(
        &mut self,
        scope: ScopeId,
        selection: Arc<tidepool_toolchain::artifacts::PublishedSourceOriginalSelection>,
    ) -> Result<super::PendingPublishedSourceOriginals, ResidentError> {
        Ok(self
            .state
            .stage_published_source_originals_in(scope, selection)?)
    }

    pub fn stage_published_source_original_selections_in(
        &mut self,
        scope: ScopeId,
        selections: Vec<super::RuntimePublishedSource>,
    ) -> Result<super::PendingPublishedSourceOriginals, ResidentError> {
        Ok(self
            .state
            .stage_published_source_original_selections_in(scope, selections)?)
    }

    fn advance_public_visibility(&mut self, scope: ScopeId) {
        self.state.advance_public_visibility(scope);
    }

    /// Capture the full declaration, binding and source-instance authority
    /// under the caller's machine checkout. Model-visible filtering belongs
    /// to [`Self::workbench_bindings_in`] and never changes this identity.
    pub fn public_visibility_snapshot_in(
        &self,
        scope: ScopeId,
    ) -> Option<super::PublicVisibilitySnapshot> {
        self.state.public_visibility_snapshot_in(scope)
    }

    pub fn begin_private_execution(
        &mut self,
        public: ScopeId,
    ) -> Result<super::PrivateExecutionAdmission, SessionError> {
        self.settle_dropped_custody();
        self.state.begin_private_execution(public)
    }

    /// Issue notebook execution and its sole terminal capability together.
    /// The decision is supplied by the creating invocation before shared
    /// admission aliases or a blocking checkout result can escape.
    pub fn begin_notebook_private_execution(
        &mut self,
        public: ScopeId,
        durable: Option<&super::RecoveryPublicOwner>,
        decision: Arc<super::PublicationDecision>,
    ) -> Result<super::PrivateExecutionCleanup, SessionError> {
        self.settle_dropped_custody();
        let admission = match durable {
            Some(owner) => self.state.begin_durable_private_execution(owner, public),
            None => self.state.begin_ephemeral_private_execution(public),
        }?;
        Ok(admission.into_cleanup(decision))
    }

    /// Close this exact execution before draining abandoned HOST inputs.
    /// The borrowed capability remains owned by the caller through errors and
    /// unwind; Ready is acknowledged only after this checkout settles.
    pub fn close_notebook_private_execution(
        &mut self,
        cleanup: &mut super::PrivateExecutionCleanup,
    ) -> Result<super::PrivateExecutionCleanupProgress, ResidentError> {
        if !self.state.has_lib()
            || self.state.lib().session_id() != cleanup.admission().session()
            || !cleanup.owner_stamp().matches(self.state.admission_owner())
        {
            return Err(ResidentError::CleanupOwnerMismatch);
        }
        let progress = cleanup.begin_cleanup()?;
        if progress == super::PrivateExecutionCleanupProgress::PublicationPending {
            return Ok(progress);
        }
        self.abort_notebook_private_continuations(cleanup)?;
        self.settle_dropped_custody();
        cleanup
            .admission()
            .finish_cleanup()
            .map_err(ResidentError::Session)
    }

    /// Abort only native frames carrying this notebook's original admission.
    /// The frame records are the inventory: successor inheritance happens
    /// before any observer runs. Forward epoch fencing does not revoke abort
    /// authority over frames in the same native owner allocation.
    pub fn abort_notebook_private_continuations(
        &mut self,
        cleanup: &super::PrivateExecutionCleanup,
    ) -> Result<(), ResidentError> {
        let admission = cleanup.admission();
        if !self.state.has_lib()
            || self.state.lib().session_id() != admission.session()
            || !Arc::ptr_eq(&admission.owner_stamp().owner, self.state.admission_owner())
        {
            return Err(ResidentError::CleanupOwnerMismatch);
        }
        let marker: ContinuationResourceOwner = admission.clone();
        let owned = self
            .parked
            .iter()
            .filter(|entry| {
                entry
                    .resource_owners
                    .iter()
                    .any(|owner| Arc::ptr_eq(owner, &marker))
            })
            .map(|entry| (entry.name.clone(), entry.id))
            .collect::<Vec<_>>();
        for (name, id) in owned {
            self.abort_continuation(&name)?;
            if self.state.parked_ids().contains(&id) {
                return Err(ResidentError::WrongContinuation {
                    attempted: name,
                    pending: self.parked.iter().map(|entry| entry.name.clone()).collect(),
                });
            }
        }
        Ok(())
    }

    /// Retain exact cleanup authority for a marked notebook frame. The host
    /// establishes its target owner before removing the notebook marker.
    pub fn notebook_continuation_cleanup(
        &self,
        cleanup: &super::PrivateExecutionCleanup,
        hole: &ResidentHole,
    ) -> Result<NotebookContinuationCleanup, ResidentError> {
        let admission = cleanup.admission();
        if !self.state.has_lib()
            || self.state.lib().session_id() != admission.session()
            || !Arc::ptr_eq(&admission.owner_stamp().owner, self.state.admission_owner())
        {
            return Err(ResidentError::CleanupOwnerMismatch);
        }
        let marker: ContinuationResourceOwner = admission.clone();
        let frame = self
            .parked
            .iter()
            .find(|frame| {
                frame.name == hole.cont_id()
                    && frame
                        .resource_owners
                        .iter()
                        .any(|owner| Arc::ptr_eq(owner, &marker))
            })
            .ok_or(ResidentError::CleanupOwnerMismatch)?;
        let realm = self
            .state
            .parked_realm(frame.id)
            .ok_or(ResidentError::CleanupOwnerMismatch)?;
        Ok(NotebookContinuationCleanup {
            stamp: admission.owner_stamp(),
            session: admission.session(),
            name: frame.name.clone(),
            id: frame.id,
            realm,
        })
    }

    fn validate_notebook_continuation_cleanup(
        &self,
        frame: &NotebookContinuationCleanup,
    ) -> Result<(), ResidentError> {
        if !self.state.has_lib()
            || self.state.lib().session_id() != frame.session
            || !Arc::ptr_eq(&frame.stamp.owner, self.state.admission_owner())
            || self.state.parked_realm(frame.id) != Some(frame.realm)
            || !self
                .parked
                .iter()
                .any(|parked| parked.id == frame.id && parked.name == frame.name)
        {
            return Err(ResidentError::CleanupOwnerMismatch);
        }
        Ok(())
    }

    /// Transfer only the original notebook marker. The target already owns
    /// this exact frame token; other source/resource custody stays native.
    pub fn transfer_notebook_continuation(
        &mut self,
        cleanup: &super::PrivateExecutionCleanup,
        token: &Arc<NotebookContinuationCleanup>,
    ) -> Result<(), ResidentError> {
        self.validate_notebook_continuation_cleanup(token)?;
        let admission = cleanup.admission();
        if admission.session() != token.session
            || !Arc::ptr_eq(&admission.owner_stamp().owner, &token.stamp.owner)
        {
            return Err(ResidentError::CleanupOwnerMismatch);
        }
        let marker: ContinuationResourceOwner = admission.clone();
        let frame = self
            .parked
            .iter_mut()
            .find(|frame| {
                frame.id == token.id
                    && frame
                        .resource_owners
                        .iter()
                        .any(|owner| Arc::ptr_eq(owner, &marker))
            })
            .ok_or(ResidentError::CleanupOwnerMismatch)?;
        let target: ContinuationResourceOwner = token.clone();
        frame.resource_owners.push(target);
        frame
            .resource_owners
            .retain(|owner| !Arc::ptr_eq(owner, &marker));
        Ok(())
    }

    /// The exact target marker follows native successors and scoped nested
    /// entries. Native records are the sole frame inventory for this owner.
    pub fn abort_transferred_notebook_continuation(
        &mut self,
        owner: &Arc<NotebookContinuationCleanup>,
    ) -> Result<(), ResidentError> {
        if !self.state.has_lib()
            || self.state.lib().session_id() != owner.session
            || !Arc::ptr_eq(&owner.stamp.owner, self.state.admission_owner())
        {
            return Err(ResidentError::CleanupOwnerMismatch);
        }
        let marker: ContinuationResourceOwner = owner.clone();
        let frames = self
            .parked
            .iter()
            .filter(|frame| {
                frame
                    .resource_owners
                    .iter()
                    .any(|candidate| Arc::ptr_eq(candidate, &marker))
            })
            .map(|frame| (frame.name.clone(), frame.id))
            .collect::<Vec<_>>();
        for (name, id) in frames {
            // No context installation chooses a realm: the native frame's
            // actual id is the abort target retained by this marker.
            if self.state.parked_realm(id).is_none() {
                return Err(ResidentError::CleanupOwnerMismatch);
            }
            self.abort_continuation(&name)?;
        }
        Ok(())
    }

    pub fn begin_ephemeral_private_execution(
        &mut self,
        public: ScopeId,
    ) -> Result<super::PrivateExecutionAdmission, SessionError> {
        self.settle_dropped_custody();
        self.state.begin_ephemeral_private_execution(public)
    }

    pub fn bind_durable_public_scope(
        &mut self,
        owner: super::RecoveryPublicOwner,
        scope: ScopeId,
    ) -> Result<(), SessionError> {
        self.state.bind_durable_public_scope(owner, scope)
    }

    pub fn prepare_notebook_generation(
        &mut self,
        scope: ScopeId,
        actor: &super::RecoveryPublicOwner,
        expected: Option<super::ActiveNotebookGeneration>,
        references: super::DurableGenerationReferences,
        source: Option<super::RuntimePublishedSource>,
    ) -> Result<super::PreparedNotebookGeneration, SessionError> {
        self.settle_dropped_custody();
        self.state
            .prepare_notebook_generation(scope, actor, expected, references, source)
    }
    pub fn capture_notebook_generation_world(
        &mut self,
        prepared: &super::PreparedNotebookGeneration,
        source: &Arc<super::RuntimeOriginalSource>,
    ) -> Result<super::AdmittedInspectionWorld, SessionError> {
        let residency = self.acquire_session_residency();
        self.state
            .capture_notebook_generation_world(prepared, source, residency, |id| {
                self.hidden_host_bindings.contains_key(&id)
            })
    }

    pub fn commit_notebook_generation_with_world(
        &mut self,
        prepared: super::PreparedNotebookGenerationWithWorld,
        publication: &Arc<super::PublicationDecision>,
        source: &super::RuntimeSourcePublicationView,
        on_visible: impl FnOnce(Arc<super::RuntimeDurablePublicReadiness>),
    ) -> Result<super::DurablePublicOwnerPublication, SessionError> {
        self.state
            .commit_notebook_generation_with_world(prepared, publication, source, on_visible)
    }

    pub fn commit_notebook_generation_with_world_continuing(
        &mut self,
        prepared: super::PreparedNotebookGenerationWithWorld,
        publication: &Arc<super::PublicationDecision>,
        source: &super::RuntimeSourcePublicationView,
        on_visible: impl FnOnce(Arc<super::RuntimeDurablePublicReadiness>),
    ) -> Result<super::DurablePublicOwnerPublication, SessionError> {
        self.state.commit_notebook_generation_with_world_continuing(
            prepared,
            publication,
            source,
            on_visible,
        )
    }

    pub fn commit_notebook_generation(
        &mut self,
        prepared: super::PreparedNotebookGeneration,
        publication: &Arc<super::PublicationDecision>,
        on_visible: impl FnOnce(Arc<super::RuntimeDurablePublicReadiness>),
    ) -> Result<super::DurablePublicOwnerPublication, SessionError> {
        self.state
            .commit_notebook_generation(prepared, publication, on_visible)
    }
    pub fn commit_notebook_generation_continuing(
        &mut self,
        prepared: super::PreparedNotebookGeneration,
        publication: &Arc<super::PublicationDecision>,
        on_visible: impl FnOnce(Arc<super::RuntimeDurablePublicReadiness>),
    ) -> Result<super::DurablePublicOwnerPublication, SessionError> {
        self.state
            .commit_notebook_generation_continuing(prepared, publication, on_visible)
    }
    pub fn active_notebook_generation(
        &self,
        actor: &super::RecoveryPublicOwner,
    ) -> Result<Option<super::ActiveNotebookGeneration>, SessionError> {
        self.state.active_notebook_generation(actor)
    }

    pub fn initialize_durable_public_scope(
        &mut self,
        owner: super::RecoveryPublicOwner,
        scope: ScopeId,
    ) -> Result<super::PublicManifestCommit, SessionError> {
        self.state.initialize_durable_public_scope(owner, scope)
    }

    pub fn initialize_durable_public_scope_with_readiness(
        &mut self,
        owner: super::RecoveryPublicOwner,
        scope: ScopeId,
    ) -> Result<super::DurablePublicOwnerPublication, SessionError> {
        self.state
            .initialize_durable_public_scope_with_readiness(owner, scope)
    }

    pub fn begin_durable_public_bootstrap(
        &mut self,
        owner: super::RecoveryPublicOwner,
        scope: ScopeId,
    ) -> Result<super::DurablePublicBootstrap, SessionError> {
        self.settle_dropped_custody();
        self.state.begin_durable_public_bootstrap(owner, scope)
    }

    pub fn publish_recovered_source_bootstrap(
        &mut self,
        bootstrap: super::DurablePublicBootstrap,
        installed: super::InstalledSourcePublication,
    ) -> Result<super::PublicManifestCommit, SessionError> {
        self.settle_dropped_custody();
        self.state
            .publish_recovered_source_bootstrap(bootstrap, installed)
    }

    pub fn publish_durable_public_bootstrap(
        &mut self,
        bootstrap: super::DurablePublicBootstrap,
    ) -> Result<super::PublicManifestCommit, SessionError> {
        self.settle_dropped_custody();
        self.state.publish_durable_public_bootstrap(bootstrap)
    }

    /// Observe attachment absence separately from a selected recovery domain.
    pub fn recovered_domain_presence(
        &self,
    ) -> Result<Option<super::RecoveredDomainPresence>, SessionError> {
        if !self.state.has_lib() {
            return Err(SessionError::WrongPublicManifestTicket);
        }
        if self.state.lib().durable_graph.is_none() {
            return Ok(None);
        }
        self.state.lib().recovered_domain_presence().map(Some)
    }

    pub fn validate_recovered_public_owner(
        &self,
        owner: &super::RecoveryPublicOwner,
    ) -> Result<bool, SessionError> {
        self.state.validate_recovered_public_owner(owner)
    }

    pub fn transfer_recovered_public_owner(
        &mut self,
        predecessor: &super::RecoveryPublicOwner,
        successor: super::RecoveryPublicOwner,
        scope: ScopeId,
        authority: Arc<dyn super::RecoverySuccessorAuthority>,
    ) -> Result<super::PublicManifestCommit, SessionError> {
        self.state
            .transfer_recovered_public_owner(predecessor, successor, scope, authority)
    }

    pub fn transfer_recovered_public_owner_with_readiness(
        &mut self,
        predecessor: &super::RecoveryPublicOwner,
        successor: super::RecoveryPublicOwner,
        scope: ScopeId,
        authority: Arc<dyn super::RecoverySuccessorAuthority>,
    ) -> Result<super::DurablePublicOwnerPublication, SessionError> {
        self.state.transfer_recovered_public_owner_with_readiness(
            predecessor,
            successor,
            scope,
            authority,
        )
    }

    pub fn seal_recovery_initialization_scope(
        &mut self,
        scope: ScopeId,
    ) -> Result<(), SessionError> {
        self.state.seal_recovery_initialization_scope(scope)
    }

    pub fn durable_public_readiness(
        &self,
        owner: &super::RecoveryPublicOwner,
        scope: ScopeId,
    ) -> Result<Arc<super::RuntimeDurablePublicReadiness>, SessionError> {
        self.state.durable_public_readiness(owner, scope)
    }

    fn admit_original_source_work_in(
        &self,
        original: &Arc<super::RuntimeOriginalSource>,
        scope: ScopeId,
    ) -> Result<(), SessionError> {
        let target = self.state.source_lease_in(scope)?;
        self.state
            .source_transaction
            .as_ref()
            .ok_or(super::SourceAdmissionError::MissingTransaction)?
            .admit_original(original, Some(target))?;
        Ok(())
    }

    /// Reserve a fresh interface for one original input. No authored cell or
    /// prepared program is needed to bind the already rooted heap value.
    pub fn admit_activation_input_in(
        &mut self,
        scope: ScopeId,
        input: RuntimeActivationInput,
    ) -> Result<RuntimeActivationInputAdmission, ResidentError> {
        self.admit_activation_input_impl(scope, input, None)
    }

    pub fn admit_activation_input_for_execution(
        &mut self,
        execution: &Arc<super::PrivateExecutionAdmission>,
        snapshot: &Arc<super::PrivatePreparationSnapshot>,
        input: RuntimeActivationInput,
    ) -> Result<RuntimeActivationInputAdmission, ResidentError> {
        self.admit_activation_input_impl(
            execution.private_scope(),
            input,
            Some((execution, snapshot)),
        )
    }

    fn admit_activation_input_impl(
        &mut self,
        scope: ScopeId,
        input: RuntimeActivationInput,
        private: Option<(
            &Arc<super::PrivateExecutionAdmission>,
            &Arc<super::PrivatePreparationSnapshot>,
        )>,
    ) -> Result<RuntimeActivationInputAdmission, ResidentError> {
        self.settle_dropped_custody();
        if !Arc::ptr_eq(&input.custody.cleanup.0, &self.custody_cleanup) {
            return Err(ResidentError::ForeignCustody);
        }
        let invalid = |reason| ResidentError::InvalidActivationInput {
            site: input.site,
            reason,
        };
        let raw = input
            .custody
            .handle
            .ok_or_else(|| invalid(ActivationInputRefusal::ReleasedHandle))?;
        if self.run_context.lexical_scope != scope {
            return Err(invalid(ActivationInputRefusal::ContextChanged));
        }
        if self
            .state
            .require_prepared()?
            .prepared_handle_of(raw)
            .is_none()
        {
            return Err(invalid(ActivationInputRefusal::ReleasedHandle));
        }
        self.admit_original_source_work_in(&input.original_source, scope)?;
        let mut digest = blake3::Hasher::new();
        digest.update(b"TidepoolOriginalLiveInput2");
        digest.update(&raw.0.to_le_bytes());
        digest.update(&input.site.to_le_bytes());
        digest.update(&input.type_evidence.commitment());
        digest.update(&input.input_type_witness.commitment());
        digest.update(&input.input_type_witness.metadata_digest());
        digest.update(&self.run_context.resource_scope.0.to_le_bytes());
        digest.update(&self.run_context.principal.identity.to_le_bytes());
        digest.update(&self.run_context.principal.incarnation.to_le_bytes());
        let reservation = match private {
            Some((execution, snapshot)) => self.state.admit_activation_binding_interface(
                execution.clone(),
                snapshot,
                input.prototype.clone(),
                *digest.finalize().as_bytes(),
            ),
            None => self.state.admit_binding_interface(
                scope,
                RuntimeActivationInput::binding_name().into(),
                input.prototype.clone(),
                *digest.finalize().as_bytes(),
            ),
        }?;
        Ok(RuntimeActivationInputAdmission {
            reservation,
            run_context: self.run_context,
            private: private.map(|(execution, snapshot)| (execution.clone(), snapshot.clone())),
            input,
        })
    }

    /// Admit one compiler-issued binder reserved for a native host payload.
    pub fn admit_world_planned_host_carrier_cell_in(
        &mut self,
        scope: ScopeId,
        plan: super::turn::RuntimeWorldCellPlan,
        binding: String,
        expected: HostBindingType,
        authority_digest: [u8; 32],
        residency: super::ResidentSessionResidency,
    ) -> Result<super::CellAdmissionWork, SessionError> {
        self.settle_dropped_custody();
        self.state.admit_world_planned_host_carrier_cell_in(
            scope,
            plan,
            binding,
            expected,
            authority_digest,
            residency,
        )
    }

    pub fn begin_durable_private_execution(
        &mut self,
        owner: &super::RecoveryPublicOwner,
        public_scope: ScopeId,
    ) -> Result<super::PrivateExecutionAdmission, SessionError> {
        self.settle_dropped_custody();
        self.state
            .begin_durable_private_execution(owner, public_scope)
    }

    pub fn begin_cell_program(
        &mut self,
        settled: super::SettledCellProgram,
    ) -> Result<Option<Arc<super::RuntimeCheckedPrefix>>, SessionError> {
        self.state.begin_cell_program(settled)
    }

    /// Capture only immutable compilation inputs. Preparing a later item
    /// cannot advance the execution cursor or authorize any retained slot.
    pub fn checked_step(
        &mut self,
        prefix: &super::RuntimeCheckedPrefix,
        item: &tidepool_toolchain::checked_cell::ExactCheckedItem,
    ) -> Result<CheckedStep, ResidentError> {
        use tidepool_toolchain::checked_cell::CheckedItemRequirement as Requirement;
        let entry = prefix
            .cell_program()
            .items()
            .get(item.index())
            .filter(|entry| entry.checked_item() == item)
            .ok_or(SessionError::StaleStagedDeclaration)?;
        Ok(match item.requirement() {
            Requirement::Declaration => CheckedStep::Declaration,
            Requirement::PureDiscard => CheckedStep::PureDiscard,
            Requirement::Executable => CheckedStep::Executable(CheckedImageRequest::new(
                entry,
                self.state.certified_image_registry(),
                self.state.prepared(),
            )?),
        })
    }

    pub fn admit_world_planned_cell_for_execution(
        &mut self,
        execution: Arc<super::PrivateExecutionAdmission>,
        plan: super::turn::RuntimeWorldCellPlan,
    ) -> Result<super::CellAdmissionWork, SessionError> {
        self.settle_dropped_custody();
        let residency = self.acquire_session_residency();
        self.state
            .admit_world_planned_cell_for_execution(execution, plan, residency)
    }

    /// Reserve against the exact atomic private input mount retained by its guard.
    pub fn admit_world_planned_cell_with_input(
        &mut self,
        execution: Arc<super::PrivateExecutionAdmission>,
        plan: super::turn::RuntimeWorldCellPlan,
        input: Option<&super::PendingHostValueWrite>,
    ) -> Result<super::CellAdmissionWork, SessionError> {
        self.settle_dropped_custody();
        let residency = self.acquire_session_residency();
        self.state
            .admit_world_planned_cell_with_input(execution, plan, input, residency)
    }

    pub fn prepare_private_execution_snapshot(
        &mut self,
        execution: Arc<super::PrivateExecutionAdmission>,
    ) -> Result<super::PrivatePreparationWork, SessionError> {
        self.settle_dropped_custody();
        let residency = self.acquire_session_residency();
        self.state
            .prepare_private_execution_snapshot(execution, residency)
    }

    /// Capture readiness and its optional exact hidden input in one checkout.
    pub fn prepare_private_execution(
        &mut self,
        execution: Arc<super::PrivateExecutionAdmission>,
        input: Option<&super::PendingHostValueWrite>,
    ) -> Result<super::PrivateCellPreparation, SessionError> {
        self.settle_dropped_custody();
        let residency = self.acquire_session_residency();
        let snapshot = self.state.prepare_private_execution_snapshot_with_input(
            execution.clone(),
            input,
            residency,
        )?;
        let operand = input
            .map(|input| {
                let binding = self.lease_bindings(&[tidepool_repr::VarId(input.id().raw())]);
                input.world_cell_operand(&self.state, execution.clone(), &snapshot, binding)
            })
            .transpose()?;
        execution.ensure_snapshot_current(&snapshot)?;
        Ok(super::PrivateCellPreparation { snapshot, operand })
    }

    pub fn prepare_private_host_carrier(
        &mut self,
        execution: Arc<super::PrivateExecutionAdmission>,
        authority_digest: [u8; 32],
    ) -> Result<Arc<super::PrivateHostCarrierPreparation>, SessionError> {
        self.settle_dropped_custody();
        let type_interfaces = self
            .host_binding_prototypes
            .iter()
            .filter(|prototype| prototype.authority_digest == authority_digest)
            .map(|prototype| prototype.compiler.type_interfaces().clone())
            .collect::<Vec<_>>();
        self.state
            .prepare_private_host_carrier(execution, authority_digest, &type_interfaces)
    }

    pub fn admit_world_planned_private_host_carrier(
        &mut self,
        preparation: Arc<super::PrivateHostCarrierPreparation>,
        plan: super::turn::RuntimeWorldCellPlan,
        binding: String,
        expected: HostBindingType,
        authority_digest: [u8; 32],
        residency: super::ResidentSessionResidency,
    ) -> Result<super::CellAdmissionWork, SessionError> {
        self.settle_dropped_custody();
        self.state.admit_world_planned_private_host_carrier(
            preparation,
            plan,
            binding,
            expected,
            authority_digest,
            residency,
        )
    }

    pub fn private_publication_diagnostic(
        &self,
        execution: &super::PrivateExecutionAdmission,
    ) -> Result<tidepool_toolchain::compiler_world::PrivatePublicationDiagnostic, SessionError>
    {
        self.state.private_publication_diagnostic(execution)
    }

    pub fn admit_world_planned_cell_with_snapshot(
        &mut self,
        execution: Arc<super::PrivateExecutionAdmission>,
        snapshot: super::PrivatePreparationWork,
        plan: super::turn::RuntimeWorldCellPlan,
        input: Option<&super::PendingHostValueWrite>,
    ) -> Result<super::CellAdmissionWork, SessionError> {
        self.settle_dropped_custody();
        self.state
            .admit_world_planned_cell_with_snapshot(execution, snapshot, plan, input)
    }

    /// Capture the actual private input through its original mount receipt.
    /// Its binding lease survives compiler waiting and uncertain delivery.
    pub fn world_cell_operand_for_input(
        &mut self,
        execution: Arc<super::PrivateExecutionAdmission>,
        snapshot: &super::PrivatePreparationSnapshot,
        input: &super::PendingHostValueWrite,
    ) -> Result<Arc<super::RuntimeWorldCellOperand>, SessionError> {
        self.settle_dropped_custody();
        input.private_hidden_mount_key(&self.state, &execution)?;
        let binding = self.lease_bindings(&[tidepool_repr::VarId(input.id().raw())]);
        input.world_cell_operand(&self.state, execution, snapshot, binding)
    }

    pub fn admit_checked_item(
        &mut self,
        prefix: Arc<super::RuntimeCheckedPrefix>,
        item: tidepool_toolchain::checked_cell::ExactCheckedItem,
    ) -> Result<Arc<super::RuntimeCheckedItemAdmission>, SessionError> {
        self.settle_dropped_custody();
        self.state.admit_checked_item(prefix, item)
    }

    /// Reserve and synchronously adopt or start one checked item on this checkout.
    /// Failure settlement remains owned until the exact Reserved phase is left.
    pub fn start_checked_item<R>(
        &mut self,
        prefix: Arc<super::RuntimeCheckedPrefix>,
        item: tidepool_toolchain::checked_cell::ExactCheckedItem,
        start: impl FnOnce(&mut Self, Arc<super::RuntimeCheckedItemAdmission>) -> R,
    ) -> Result<R, SessionError> {
        self.settle_dropped_custody();
        let reserved = self.state.reserve_checked_item_start(prefix, item)?;
        Ok(start(self, Arc::clone(reserved.admission())))
    }

    /// Settle the compiler's proof that this observation requires no execution.
    pub fn adopt_checked_pure_discard(
        &mut self,
        admission: Arc<super::RuntimeCheckedItemAdmission>,
    ) -> Result<Vec<String>, SessionError> {
        if admission.prefix().admission().lexical_scope() != self.run_context.lexical_scope {
            return Err(SessionError::StaleStagedDeclaration);
        }
        let warnings = admission
            .item()
            .pure_discard_warnings()
            .ok_or(SessionError::StaleStagedDeclaration)?;
        self.settle_dropped_custody();
        self.state.adopt_checked_pure_discard(&admission)?;
        Ok(warnings.to_vec())
    }

    pub fn adopt_checked_declaration(
        &mut self,
        admission: Arc<super::RuntimeCheckedItemAdmission>,
    ) -> Result<super::DeclarationPlaneCommit, SessionError> {
        if admission.prefix().admission().lexical_scope() != self.run_context.lexical_scope {
            return Err(SessionError::StaleStagedDeclaration);
        }
        self.settle_dropped_custody();
        self.state.adopt_checked_declaration(admission)
    }

    /// Finalize the current writes selected by this resident owner. Private
    /// host input carriers retain native dependencies but never become public
    /// value heads.
    pub fn freeze_private_execution(
        &mut self,
        admission: &super::PrivateExecutionAdmission,
    ) -> Result<Arc<super::FrozenWorldExecution>, SessionError> {
        self.settle_dropped_custody();
        self.state.freeze_private_execution(admission)
    }

    pub fn restage_execution_publication(
        &mut self,
        owner: super::RecoveryPublicOwner,
        intent: Arc<super::FrozenWorldExecution>,
    ) -> Result<super::ExecutionPublication, SessionError> {
        self.state.restage_execution_publication(owner, intent)
    }

    pub fn restage_ephemeral_execution_publication(
        &mut self,
        intent: Arc<super::FrozenWorldExecution>,
    ) -> Result<super::ExecutionPublication, SessionError> {
        self.settle_dropped_custody();
        self.state.restage_ephemeral_execution_publication(intent)
    }

    pub fn revalidate_declaration_rejection(
        &self,
        rejected: &super::RejectedDeclarationPublication,
    ) -> Result<super::DeclarationPublicationRejection, SessionError> {
        self.state.revalidate_declaration_rejection(rejected)
    }

    /// Freeze the exact activation input through its recipient's World intent.
    /// Input type/root/renderer evidence retains its original producer source.
    pub fn snapshot_activation_publication(
        &mut self,
        execution: &super::PrivateExecutionAdmission,
        input: &RuntimeActivationPreviewAdmission,
    ) -> Result<super::PublicManifestBase, ResidentError> {
        self.settle_dropped_custody();
        self.validate_mounted_activation_input(&input.mounted)?;
        if input.mounted_scope() != execution.private_scope()
            || !Arc::ptr_eq(&input.owner, self.state.admission_owner())
            || input.owner_epoch != self.state.admission_owner().epoch()
            || self
                .current_decl_heads_in(execution.public_scope())
                .iter()
                .any(|(name, _)| name == "sessionInput")
        {
            return Err(ResidentError::ActivationPreviewRefused {
                binding: input.mounted.binding,
            });
        }
        let intent = self.state.freeze_private_execution_with_selection(
            execution,
            super::paired_publication::FrozenBindingSelection::ActivationInput(input),
        )?;
        let publication = match execution.durable_owner.clone() {
            Some(owner) => self.state.restage_execution_publication(owner, intent),
            None => self.state.restage_ephemeral_execution_publication(intent),
        }?;
        match publication {
            super::ExecutionPublication::Bindings(base) => Ok(base),
            // Activation cannot author declarations. Its original frozen intent
            // stays retained by the execution when an unexpected suffix refuses.
            super::ExecutionPublication::Declarations(_) => {
                Err(SessionError::StaleStagedDeclaration.into())
            }
        }
    }

    pub fn attempt_public_manifest(
        &mut self,
        ticket: super::StagedPublicManifest,
        decision: &Arc<super::PublicationDecision>,
    ) -> Result<super::PublicationAttempt, SessionError> {
        self.state.attempt_public_manifest(ticket, decision)
    }
    pub fn attempt_public_manifest_admitted(
        &mut self,
        ticket: super::StagedPublicManifest,
        claim: impl FnOnce() -> Option<super::PublicationClaim>,
    ) -> Result<super::PublicationAttempt, SessionError> {
        self.state.attempt_public_manifest_admitted(ticket, claim)
    }
    pub fn restage_publication_metadata(
        &mut self,
        certified: super::CertifiedPublication,
    ) -> Result<super::PublicationAttempt, SessionError> {
        self.state.restage_publication_metadata(certified)
    }

    fn install_prepared_with_sources(
        &mut self,
        prepared: tidepool_repr::execution_schema::PreparedProgram,
        metadata: &DataConTable,
    ) -> Result<(ProgramId, NativeSourceCustody), PreparedRuntimeError> {
        self.state
            .install_prepared_with_sources(prepared, Some(metadata))
    }

    fn retire_failed_turn_source_instances(
        &mut self,
        scope: ScopeId,
        keys: &tidepool_codegen::binding_table::SourceScopeAdmission,
    ) {
        if !keys.is_empty() {
            assert!(
                self.state.retire_failed_turn_source_instances(scope, keys),
                "failed turn retains its exact newly registered source roots"
            );
            self.advance_public_visibility(scope);
        }
    }

    /// Observe only the continuation events caused by this checkout's host
    /// operation. Restore the previous observer even if the operation panics;
    /// a later checkout must never inherit another caller's cleanup owner.
    pub fn with_continuation_observer<T>(
        &mut self,
        observer: Arc<dyn Fn(ResidentContinuationEvent) + Send + Sync>,
        operation: impl FnOnce(&mut Self) -> T,
    ) -> T {
        let previous = self.continuation_observer.replace(observer);
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| operation(self)));
        self.continuation_observer = previous;
        match result {
            Ok(value) => value,
            Err(panic) => std::panic::resume_unwind(panic),
        }
    }

    /// Retain the supplied host lease on each native frame parked by this
    /// operation. Exact frame retirement, realm closure, or native session
    /// destruction releases it. The lease must not own this session or its
    /// registry. Nested operations accumulate owners. Restore the prior
    /// selection even when the operation panics.
    pub fn with_continuation_resource_owner<T>(
        &mut self,
        owner: ContinuationResourceOwner,
        operation: impl FnOnce(&mut Self) -> T,
    ) -> T {
        let previous = self.continuation_resource_owners.len();
        self.continuation_resource_owners.push(owner);
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| operation(self)));
        self.continuation_resource_owners.truncate(previous);
        match result {
            Ok(value) => value,
            Err(panic) => std::panic::resume_unwind(panic),
        }
    }

    /// Attach a host lease to the exact already parked frame. Resume carries
    /// it forward; abort, realm closure and machine loss release that owner.
    pub fn retain_continuation_resource_owner(
        &mut self,
        hole: &ResidentHole,
        owner: Arc<dyn std::any::Any + Send + Sync>,
    ) -> Result<(), ResidentError> {
        let frame = self
            .parked
            .iter_mut()
            .find(|frame| frame.name == hole.cont_id())
            .ok_or_else(|| ResidentError::WrongContinuation {
                attempted: hole.cont_id().to_owned(),
                pending: vec![],
            })?;
        if !frame
            .resource_owners
            .iter()
            .any(|old| Arc::ptr_eq(old, &owner))
        {
            frame.resource_owners.push(owner);
        }
        Ok(())
    }

    /// Accumulate `decls` on the persistent declaration environment (mirrors the repl's
    /// `Session::define_scoped`): a declaration turn appends to the gen-versioned
    /// `Lib.G<g>` module a later turn imports. Requires a persistent declaration environment (`Some(lib)`
    /// at bootstrap). Each node's declaration environment is independent, so a parent's accumulated
    /// declarations survive across a child run on a different node.
    pub fn define_scoped(
        &mut self,
        decls: &[&str],
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
    ) -> Result<tidepool_repr::Generation, SessionError> {
        self.define_scoped_in(ScopeId::ROOT, decls, settlement)
    }

    /// Scoped [`Self::define_scoped`]: append to `scope`'s own decl tip, which
    /// already re-exports its ancestors' — so the definition is visible to
    /// `scope` and its descendants and to nobody else. `define_scoped(d) ==
    /// define_scoped_in(ScopeId::ROOT, d)`.
    pub fn define_scoped_in(
        &mut self,
        scope: ScopeId,
        decls: &[&str],
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
    ) -> Result<tidepool_repr::Generation, SessionError> {
        self.state.define_scoped_in(scope, decls, settlement)
    }

    /// Commit declarations against frontend-owned imports without recording
    /// those trusted imports as user-authored workbench state.
    pub fn define_scoped_with_imports_in(
        &mut self,
        scope: ScopeId,
        decls: &[&str],
        imports: &SourceImports,
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
    ) -> Result<tidepool_repr::Generation, SessionError> {
        self.state
            .define_scoped_with_imports_in(scope, decls, imports, settlement)
    }

    pub fn stage_declarations_in(
        &mut self,
        scope: ScopeId,
        receipt: &super::DeclarationReceipt,
        imports: &super::SourceImports,
        source_layer: &[PathBuf],
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
    ) -> Result<super::StagedDeclaration, SessionError> {
        self.state
            .stage_declarations_in(scope, receipt, imports, source_layer, settlement)
    }

    /// The checkout-only half of staging a declaration off-checkout: see
    /// [`PersistentSession::render_declaration_candidate_in`].
    pub fn render_declaration_candidate_in(
        &mut self,
        scope: ScopeId,
        receipt: &super::DeclarationReceipt,
        imports: &super::SourceImports,
    ) -> Result<
        (
            super::DeclarationCandidateRender,
            Vec<(tidepool_repr::SessionVarId, String)>,
        ),
        SessionError,
    > {
        self.state
            .render_declaration_candidate_in(scope, receipt, imports)
    }

    pub fn commit_declaration_receipt_in(
        &mut self,
        scope: ScopeId,
        receipt: &super::DeclarationReceipt,
        imports: &SourceImports,
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
    ) -> Result<super::DeclarationPlaneCommit, SessionError> {
        self.state
            .commit_declaration_receipt_in(scope, receipt, imports, settlement)
    }

    pub fn adopt_staged_declaration_in(
        &mut self,
        staged: super::StagedDeclaration,
    ) -> Result<super::DeclarationPlaneCommit, SessionError> {
        self.state.adopt_staged_declaration_in(staged)
    }

    pub fn discard_staged_declaration(&self, staged: &super::StagedDeclaration) {
        self.state.discard_staged_declaration(staged);
    }

    /// The compiler-issued cumulative lexical interface for ROOT.
    pub fn session_import_module(&self) -> Option<String> {
        self.session_import_module_in(ScopeId::ROOT)
    }

    /// The actual cumulative declaration interface retained by this scope.
    pub fn session_import_module_in(&self, scope: ScopeId) -> Option<String> {
        self.state.compile_view_in(scope)?.library_import_module()
    }

    #[must_use]
    pub fn next_declaration_module(&self) -> Option<tidepool_repr::SessionModule> {
        self.state.next_lib_module()
    }

    /// The persistent declaration environment include directory to add to a later turn's compile search
    /// path (so `import Lib.G<g>` resolves), or `None` with no persistent declaration environment.
    pub fn lib_include_dir(&self) -> Option<PathBuf> {
        self.state.lib_include_dir().map(Path::to_path_buf)
    }

    /// The consumed value generation. Compiler admissions reserve complete
    /// identity ranges before compilation; settlement retains those identities.
    pub fn val_gen(&self) -> Generation {
        self.state.val_gen()
    }

    /// The owning library's shared allocation ceiling, captured while
    /// the parent owner is checked out. It grants no lexical scope.
    pub fn declaration_generation_high_water(&self) -> Result<Option<Generation>, SessionError> {
        self.state
            .has_lib()
            .then(|| self.state.lib().durable_allocation_ceiling())
            .transpose()
    }

    /// Burn both namespace floors before retained compilation or local issuance.
    /// The library owner persists the fence without changing any scope tip.
    pub fn initialize_captured_declaration_high_water(
        &mut self,
        generation: Generation,
    ) -> Result<(), SessionError> {
        if !self.state.has_lib() {
            return Err(SessionError::MissingDeclarationLibrary);
        }
        self.state
            .lib_mut()
            .initialize_captured_declaration_high_water(generation)
    }

    /// Raise the value allocator past retained native value identities.
    /// This advances an inherited or already-issued identity, without minting
    /// authority. Both namespaces share the library's durable reservation fence.
    pub fn set_val_gen(&mut self, generation: Generation) {
        self.state.set_val_gen(generation);
    }

    /// Retain prepared closure dependencies through the existing binding owner.
    /// Reserved future bindings can be leased before they materialize.
    pub fn lease_bindings(&mut self, referenced: &[tidepool_repr::VarId]) -> BindingLease {
        self.settle_dropped_custody();
        self.state
            .lease_binding_ids(referenced.iter().copied().map(SessionVarId::from_var))
    }

    pub fn retain_lexical_scope(
        &mut self,
        source: ScopeId,
    ) -> Result<Arc<super::RuntimeLexicalScopeLease>, ResidentError> {
        self.settle_dropped_custody();
        Ok(self.state.retain_lexical_scope(source)?)
    }

    pub fn mint_scope_from_lease(
        &mut self,
        lease: &super::RuntimeLexicalScopeLease,
    ) -> Result<ScopeId, ResidentError> {
        self.settle_dropped_custody();
        Ok(self.state.mint_scope_from_lease(lease)?)
    }

    pub fn validate_lexical_scope_lease(
        &self,
        scope: ScopeId,
        lease: &super::RuntimeLexicalScopeLease,
    ) -> Result<(), ResidentError> {
        Ok(self.state.validate_lexical_scope_lease(scope, lease)?)
    }

    pub fn validate_initial_lexical_scope(
        &self,
        lease: &super::RuntimeLexicalScopeLease,
        target: ScopeId,
    ) -> Result<(), ResidentError> {
        Ok(self.state.validate_initial_lexical_scope(lease, target)?)
    }

    /// The materialized bindings visible while a compiled cell waits to run.
    /// A later item in that same cell may still import one of these identities
    /// after an earlier item shadows its public name, so preparation retains
    /// this exact source environment through the cell's execution prefix.
    #[must_use]
    pub fn visible_binding_ids_in(&self, scope: ScopeId) -> Vec<tidepool_repr::VarId> {
        self.state
            .bindings()
            .iter_current_in(self.state.scope_tree(), scope)
            .into_iter()
            .map(|(_, entry)| entry.id.var())
            .collect()
    }

    /// Publish a GHC-typed alias of an already captured value in this actor's
    /// lexical scope. The compiled alias interface supplies the new name,
    /// identity, module and type; this path shares the source's registered
    /// root slot and never evaluates or roots the value again. The source and
    /// its dependencies remain leased until the caller drops `lease`, after
    /// which the binding table's alias dependency tracks the current name.
    pub fn publish_captured_alias_in(
        &mut self,
        scope: ScopeId,
        source: SessionVarId,
        alias: &BoundBinder,
        generation: Generation,
        lease: &BindingLease,
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
    ) -> Result<super::ValuePlaneCommit, ResidentError> {
        self.settle_dropped_custody();
        if !self.state.scope_tree().is_live(scope) {
            return Err(SessionError::DeadScope(scope).into());
        }
        if !Arc::ptr_eq(&lease.cleanup.0, &self.custody_cleanup) {
            return Err(BindingAliasError::ForeignLease.into());
        }
        if !lease.retained.contains(&source) {
            return Err(BindingAliasError::SourceNotLeased(source).into());
        }
        let source_entry = self
            .state
            .bindings()
            .get(source)
            .ok_or(BindingAliasError::MissingSource(source))?;
        if source_entry.scope != scope {
            return Err(BindingAliasError::WrongScope {
                binding: source,
                actual: source_entry.scope,
                expected: scope,
            }
            .into());
        }
        let mut value = source_entry.value.clone();
        // A prepared alias shares the source's handle, but a later
        // turn imports it by ITS OWN thin value module and name, so the
        // recorded identity is re-minted for the alias.
        let BoundValue { identity, .. } = &mut value;
        identity.module = alias.module.clone();
        identity.occurrence = alias.name.clone();
        let id = SessionVarId::from_extract(alias.var_id);
        if self.state.bindings().get(id).is_some() {
            return Err(BindingAliasError::IdentityInUse(id).into());
        }
        let module = SessionModule::val(generation);
        if alias.module != module.module_name() {
            return Err(BindingAliasError::WrongModule.into());
        }
        if self
            .state
            .resolve_in(scope, &alias.name)
            .is_some_and(|entry| entry.module.gen().0 >= generation.0)
        {
            return Err(BindingAliasError::StaleGeneration.into());
        }
        let committed = self.state.publish_alias_in(
            scope,
            BindingEntry {
                name: BindingName(alias.name.clone()),
                id,
                module,
                value,
                type_display: Some(alias.type_display.clone()),
                defining_expr: None,
                scope,
            },
            source,
            settlement,
        )?;
        self.state.set_val_gen(generation);
        self.advance_public_visibility(scope);
        self.prune_binding_metadata();
        Ok(committed)
    }

    fn prune_binding_metadata(&mut self) {
        self.state.prune_binding_provenance();
        let mut removed_generic = false;
        self.hidden_host_bindings.retain(|id, kind| {
            let live = self.state.bindings().get(*id).is_some();
            removed_generic |= !live && *kind == HiddenHostBinding::Generic;
            live
        });
        if removed_generic {
            self.state.advance_compiler_input_revision();
        }
    }

    /// The live `Val.G<g>` module names to inject (`--inject-val`) so a turn can
    /// reference earlier value bindings — ALL live gens (incl. shadowed).
    pub fn inject_val_modules(&self) -> Vec<String> {
        self.state.live_val_modules()
    }

    /// The CURRENT `Val.G<g>` module per still-live name — what a turn IMPORTS
    /// (unqualified) so the reference typechecks. Excludes shadowed older gens
    /// (those are injected but not imported, to avoid an ambiguous occurrence).
    pub fn current_val_modules(&self) -> Vec<String> {
        self.state.current_val_modules()
    }

    /// Scoped [`Self::current_val_modules`]: the `Val.G<g>` module per name
    /// VISIBLE at `scope` — its own frame first, then each ancestor's, nearest
    /// frame winning. A sibling scope's bindings are never in this list, so a
    /// turn compiled here cannot even name them.
    pub fn current_val_modules_in(&self, scope: ScopeId) -> Vec<String> {
        self.state.current_val_modules_in(scope)
    }

    #[cfg(test)]
    pub(super) fn retained_checked_value_artifact(
        &self,
        module: SessionModule,
    ) -> Option<&Arc<tidepool_toolchain::checked_cell::CheckedValueArtifact>> {
        self.state.retained_checked_value_artifact(module)
    }

    /// Immutable compile environment for `scope`, suitable for carrying out of
    /// a registry peek before a blocking GHC invocation.
    pub fn compile_view_in(&self, scope: ScopeId) -> Option<super::SessionCompileView> {
        let hidden = self
            .state
            .bindings()
            .iter_current_in(self.state.scope_tree(), scope)
            .into_iter()
            .filter(|(_, entry)| self.hidden_host_bindings.contains_key(&entry.id))
            .map(|(name, _)| name.0.clone())
            .collect::<Vec<_>>();
        self.state
            .compile_view_in(scope)
            .map(|view| view.hide_value_names(&hidden))
    }

    /// Capture the runtime's immutable scope snapshot. A cold cache builds it;
    /// warm captures reuse it without enumerating values. Capturing does not
    /// force the digest. The result conveys observation, not admission authority.
    pub fn capture_inspection_scope_in(
        &self,
        scope: ScopeId,
        source_revision: &[u8],
        selected_imports: &super::SourceImports,
        inputs: &super::RuntimeCompileInputs,
        actor: Option<&super::InspectionActorObservation>,
        label: super::NameScope,
    ) -> Result<super::InspectionScopeSnapshot, SessionError> {
        self.state.capture_inspection_scope_in(
            scope,
            source_revision,
            selected_imports,
            inputs,
            actor,
            label,
        )
    }

    /// Capture a logical-world observation before constructing a compile view.
    pub fn capture_inspection_world_in(
        &mut self,
        scope: ScopeId,
        source: &super::GenerationArtifactReference,
        original_source: &Arc<super::RuntimeOriginalSource>,
    ) -> Result<super::AdmittedInspectionWorld, SessionError> {
        let residency = self.acquire_session_residency();
        self.state
            .capture_inspection_world_in(scope, source, original_source, residency, |id| {
                self.hidden_host_bindings.contains_key(&id)
            })
    }

    pub fn capture_published_source_world(
        &mut self,
        pending: super::PendingPublishedSourceOriginals,
        source: &super::GenerationArtifactReference,
        original_source: &Arc<super::RuntimeOriginalSource>,
    ) -> Result<super::AdmittedPublishedSourceWorld, SessionError> {
        let residency = self.acquire_session_residency();
        self.state.capture_published_source_world(
            pending,
            source,
            original_source,
            residency,
            |id| self.hidden_host_bindings.contains_key(&id),
        )
    }

    pub fn capture_published_source_bootstrap_world(
        &mut self,
        scope: ScopeId,
        selections: Vec<super::RuntimePublishedSource>,
        bootstrap: Option<super::DurablePublicBootstrap>,
        source: &super::GenerationArtifactReference,
        original_source: &Arc<super::RuntimeOriginalSource>,
    ) -> Result<super::AdmittedPublishedSourceWorld, SessionError> {
        let residency = self.acquire_session_residency();
        self.state.capture_published_source_bootstrap_world(
            scope,
            selections,
            bootstrap,
            source,
            original_source,
            residency,
            |id| self.hidden_host_bindings.contains_key(&id),
        )
    }

    pub fn commit_published_source_world(
        &mut self,
        completed: super::CompletedPublishedSourceWorld,
        publication: &Arc<super::PublicationDecision>,
    ) -> Result<super::PublicManifestCommit, SessionError> {
        self.state
            .commit_published_source_world(completed, publication)
    }

    pub fn publish_source_bootstrap_world(
        &mut self,
        completed: super::CompletedPublishedSourceWorld,
    ) -> Result<super::PublicManifestCommit, SessionError> {
        self.state.publish_source_bootstrap_world(completed)
    }

    /// Issue finite work custody while holding the actual resident machine.
    pub fn acquire_session_residency(&mut self) -> ResidentSessionResidency {
        ResidentSessionResidency(CustodyLease::new(Arc::clone(&self.custody_cleanup)))
    }

    /// Attach only the world returned by the runner for this unchanged base.
    pub fn install_inspection_world_if_current<A>(
        &mut self,
        completed: &super::CompletedInspectionWorld<A>,
        source: &super::GenerationArtifactReference,
        original_source: &Arc<super::RuntimeOriginalSource>,
    ) -> bool {
        self.state
            .install_inspection_world_if_current(completed, source, original_source)
    }

    /// Consume an observation at its exact current source/base. Private
    /// observations retain their temporary World without replacing execution.
    pub fn consume_inspection_world_if_current<A>(
        &mut self,
        completed: &super::CompletedInspectionWorld<A>,
        source: &super::GenerationArtifactReference,
        original_source: &Arc<super::RuntimeOriginalSource>,
    ) -> bool {
        self.state
            .consume_inspection_world_if_current(completed, source, original_source)
    }

    /// Install an acquired world only while its exact source/base is current.
    pub fn install_compiler_world_if_current(
        &mut self,
        completed: &super::CompletedCompilerWorld,
        source: &super::GenerationArtifactReference,
        original_source: &Arc<super::RuntimeOriginalSource>,
    ) -> bool {
        self.state.install_compiler_world_association_if_current(
            &completed.association,
            &completed.custody,
            &completed.cancellation,
            source,
            original_source,
        )
    }

    /// Validate the exact installed World while its publication fence is held.
    pub fn with_current_compiler_world<T>(
        &self,
        completed: &super::CompletedCompilerWorld,
        publication: &super::RuntimeSourcePublicationView,
        action: impl FnOnce() -> T,
    ) -> Result<T, SessionError> {
        self.state
            .with_current_compiler_world(completed, publication, action)
    }

    /// Capture checked value inputs while the matching resident view is owned.
    pub fn capture_inspection_inputs(
        &self,
        view: &super::SessionCompileView,
    ) -> Result<super::AdmittedInspectionInputs, SessionError> {
        tidepool_toolchain::timing::record_host_work(
            tidepool_toolchain::timing::HostWorkCounter::InspectionInputCapture,
            1,
        );
        let current = self
            .compile_view_in(view.lexical_scope())
            .ok_or(SessionError::DeadScope(view.lexical_scope()))?;
        if current.session() != view.session() || !current.is_current_for(view) {
            return Err(SessionError::StaleStagedDeclaration);
        }
        let values = self.state.capture_value_interfaces(view)?;
        Ok(super::AdmittedInspectionInputs::capture(
            view.clone(),
            values,
        ))
    }

    pub fn compile_view_for_execution(
        &self,
        execution: &super::PrivateExecutionAdmission,
    ) -> Result<super::SessionCompileView, SessionError> {
        self.state.compile_view_for_execution(execution)?;
        self.compile_view_in(execution.private_scope())
            .map(super::SessionCompileView::with_scoped_injection)
            .ok_or(SessionError::DeadScope(execution.private_scope()))
    }

    /// Capture an exact, selective declaration surface from `scope` for a
    /// fresh actor's model-visible environment.
    pub fn exact_exports_in(
        &self,
        scope: ScopeId,
        heads: &[&str],
    ) -> Result<super::ExactExportSurface, super::ExactExportError> {
        self.state.exact_exports_in(scope, heads)
    }

    pub fn exact_exports_in_namespace(
        &self,
        scope: ScopeId,
        namespace: tidepool_toolchain::declaration_join::ExportNamespace,
        heads: &[&str],
    ) -> Result<super::ExactExportSurface, super::ExactExportError> {
        self.state
            .exact_exports_in_namespace(scope, namespace, heads)
    }

    /// Exact declaration-head incarnations visible from `scope`.
    ///
    /// Actor sealing pairs this with compiler-produced nominal heads so a
    /// same-spelled declaration introduced after a live program was compiled
    /// cannot replace the program's original type.
    #[must_use]
    pub fn current_decl_heads_in(&self, scope: ScopeId) -> Vec<(String, u64)> {
        self.state.lib().current_decl_heads_in(scope)
    }

    /// The most recently parked hole (top of the stack), if any.
    ///
    /// Use [`Self::parked_holes`] when the caller needs the complete registry.
    pub fn pending_continuation(&self) -> Option<&str> {
        self.parked.last().map(|entry| entry.name.as_str())
    }

    /// Every parked hole, insertion-ordered (oldest first).
    pub fn parked_holes(&self) -> Vec<&str> {
        self.parked
            .iter()
            .map(|entry| entry.name.as_str())
            .collect()
    }

    /// Runtime resource scope owning one parked continuation. Lifecycle
    /// interpreters use this to distinguish installed-program suspensions from
    /// disposable workbench fragments without trusting request payload data.
    #[must_use]
    pub fn parked_realm(&self, hole: &ResidentHole) -> Option<RealmId> {
        self.parked_realm_named(hole.cont_id())
    }

    /// Read the realm of an already registered frame without minting a resume token.
    #[must_use]
    pub fn parked_realm_named(&self, cont_id: &str) -> Option<RealmId> {
        let entry = self.parked.iter().find(|entry| entry.name == cont_id)?;
        self.state.parked_realm(entry.id)
    }

    #[must_use]
    pub fn parked_program_provenance(&self, hole: &ResidentHole) -> Option<Arc<ProgramProvenance>> {
        let entry = self
            .parked
            .iter()
            .find(|entry| entry.name == hole.cont_id())?;
        Some(Arc::clone(&entry.provenance))
    }

    /// The declaration context issued when this actual native frame parked.
    /// It contains immutable facts, not a continuation or installation grant.
    pub fn parked_request_declaration(
        &self,
        hole: &ResidentHole,
    ) -> Option<&Arc<super::prepared::PreparedRequestDeclaration>> {
        let entry = self
            .parked
            .iter()
            .find(|entry| entry.name == hole.cont_id())?;
        self.state.parked_realm(entry.id)?;
        Some(&entry.request_context)
    }

    /// Retain source custody for the actual suspended site, including raw tools
    /// which have no activation input or compiler-authenticated input witness.
    pub fn parked_original_source(
        &mut self,
        hole: &ResidentHole,
    ) -> Result<Arc<super::RuntimeOriginalSource>, ResidentError> {
        let invalid = || ResidentError::MissingOriginalSourceContinuation {
            hole: hole.cont_id().to_owned(),
        };
        let entry = self
            .parked
            .iter()
            .find(|entry| entry.name == hole.cont_id())
            .ok_or_else(invalid)?;
        let site = self
            .state
            .prepared_mut()
            .and_then(|engine| engine.parked_site(entry.id))
            .ok_or_else(invalid)?;
        entry.provenance.original_sources.require_unique(site)
    }

    /// Whether the session has no parked frames (ready and quiescent).
    pub fn is_idle(&self) -> bool {
        self.parked.is_empty()
    }

    /// Select the resource ownership and lexical environment for subsequent
    /// work on this checkout.
    ///
    /// Validation happens before assignment, so a dead lexical scope leaves
    /// both halves of the previous context unchanged.
    pub fn set_run_context(&mut self, context: SessionRunContext) -> Result<(), ResidentError> {
        if !self.state.scope_tree().is_live(context.lexical_scope) {
            return Err(SessionError::DeadScope(context.lexical_scope).into());
        }
        self.run_context = context;
        Ok(())
    }

    /// Select request routing and live-value crossing without changing the
    /// current execution principal or resource scopes.
    pub fn set_effect_execution(
        &mut self,
        effect_policy: EffectRunPolicy,
        live_payload: LivePayloadPolicy,
    ) {
        self.state.set_effect_execution(effect_policy, live_payload);
    }

    /// Settle dropped custody, then select one actor's authority/scopes and request policy.
    /// Validation precedes both assignments, so a dead lexical scope
    /// cannot leave half of another actor's execution contract installed.
    pub fn set_actor_execution(
        &mut self,
        context: SessionRunContext,
        effect_policy: EffectRunPolicy,
        live_payload: LivePayloadPolicy,
    ) -> Result<(), ResidentError> {
        self.settle_dropped_custody();
        if !self.state.scope_tree().is_live(context.lexical_scope) {
            return Err(SessionError::DeadScope(context.lexical_scope).into());
        }
        self.run_context = context;
        self.set_effect_execution(effect_policy, live_payload);
        Ok(())
    }

    /// The context currently selected for resident-session entries.
    #[must_use]
    pub fn run_context(&self) -> SessionRunContext {
        self.run_context
    }

    /// Request policy currently selected for resident entries.
    #[must_use]
    pub fn effect_policy(&self) -> EffectRunPolicy {
        self.state.effect_policy()
    }

    /// Live-value crossing policy currently installed with the effect stack.
    #[must_use]
    pub fn live_payload_policy(&self) -> LivePayloadPolicy {
        self.state.live_payload_policy()
    }

    /// Scope exit for `realm`: close the realm
    /// on the machine (frames dropped, roots deregistered, handles released)
    /// and RECONCILE this session's parked-hole list against the machine's
    /// surviving frame ids — the machine is the ground truth, so holes whose
    /// frames the close dropped disappear here too, and sibling realms'
    /// holes are untouched. Returns `(frames_dropped, handles_released)`;
    /// `(0, 0)` when the machine is not yet booted or the resource scope owns
    /// nothing (idempotent).
    pub fn close_realm(&mut self, realm: RealmId) -> (usize, usize) {
        self.settle_dropped_custody();
        let counts = self.state.close_realm(realm);
        let survivors = self.state.parked_ids();
        let (surviving, retired): (Vec<_>, Vec<_>) = std::mem::take(&mut self.parked)
            .into_iter()
            .partition(|entry| survivors.contains(&entry.id));
        // Native close has committed. Publish the complete surviving index
        // before an observer or retired metadata's host owner can unwind.
        self.parked = surviving;
        for entry in retired {
            if let Some(observer) = &self.continuation_observer {
                observer(ResidentContinuationEvent::Retired(entry.name.clone()));
            }
            drop(entry);
        }
        counts
    }

    /// Prepared-machine residency counters, or `None` before bootstrap.
    #[must_use]
    pub fn residency(&self) -> Option<tidepool_codegen::prepared_program::ResidencyCounts> {
        self.state.residency()
    }

    #[cfg(test)]
    pub(in crate::session) fn historical_source_graph_in_for_test(
        &self,
        scope: ScopeId,
    ) -> (
        Vec<tidepool_toolchain::artifact_inventory::ArtifactDescriptor>,
        tidepool_toolchain::artifact_inventory::ArtifactGraphSelection,
    ) {
        let context = self.state.lib().current_exact_context_in(scope).unwrap();
        (
            context.artifact_view().descriptors(),
            context.artifact_view().capture_graph_selection(),
        )
    }

    #[cfg(test)]
    pub(in crate::session) fn historical_source_records_in_for_test(
        &self,
        scope: ScopeId,
    ) -> Vec<std::sync::Weak<AuthoredNativeSource>> {
        self.state
            .lib()
            .tips
            .get(&scope)
            .into_iter()
            .flat_map(|tip| tip.native_sources.rows.values())
            .flat_map(|candidates| candidates.iter().map(Arc::downgrade))
            .collect()
    }

    #[cfg(test)]
    pub(in crate::session) fn native_source_for_site_for_test(
        &self,
        code: tidepool_repr::native_code::NativeCodeId,
        site: u64,
    ) -> Result<Vec<Arc<super::RuntimeOriginalSource>>, ResidentError> {
        match self.state.prepared() {
            Some(engine) => engine.native_source_for_site_for_test(code, site),
            None => Ok(Vec::new()),
        }
    }

    #[cfg(test)]
    pub(in crate::session) fn native_source_codes_in_for_test(
        &self,
        scope: ScopeId,
    ) -> std::collections::BTreeSet<tidepool_repr::native_code::NativeCodeId> {
        self.state
            .bindings()
            .source_instances_in(self.state.scope_tree(), scope)
            .into_iter()
            .map(|lease| lease.binding_key())
            .collect()
    }

    #[cfg(test)]
    pub(super) fn assert_checked_native_source_selection(
        &mut self,
        code: &TurnCode<'_>,
        sibling: &TurnCode<'_>,
    ) {
        let scope = self.run_context().lexical_scope;
        let registry = self.state.certified_image_registry();
        let plan = Arc::new(
            super::prepared::NativeInstantiationPlan::prepare_code(code, &registry)
                .expect("honest checked native plan"),
        );
        let before = self.state.public_visibility_snapshot_in(scope).unwrap();
        let residency = self.state.residency();
        let mut mismatched = code.clone();
        mismatched
            .certification
            .to_mut()
            .as_mut()
            .unwrap()
            .linked_target = sibling.certification().unwrap().linked_target.clone();
        assert!(matches!(
            super::prepared::NativeInstantiationPlan::prepare_code(&mismatched, &registry),
            Err(PreparedRuntimeError::CertifiedTargetOwners { .. })
        ));

        // A coherent sibling code/selection pair can pass image preparation.
        // Neither its products nor its code may consume this item's source.
        let mut crossed = sibling.clone();
        *crossed.certification.to_mut() = mismatched.certification.into_owned();
        let crossed_plan = Arc::new(
            super::prepared::NativeInstantiationPlan::prepare_code(&crossed, &registry)
                .expect("sibling retains its actual prepared owner"),
        );
        let sources = code
            .certification()
            .unwrap()
            .current_native_sources(code.prepared())
            .unwrap()
            .unwrap();
        assert!(matches!(
            super::prepared::NativeInstallationSources::current(&crossed_plan, &sources),
            Err(PreparedRuntimeError::NativeSourceEvidence(_))
        ));
        assert!(
            matches!(
                self.state
                    .resolve_native_turn_in(scope, &crossed, crossed_plan),
                Err(PreparedRuntimeError::NativeSourceEvidence(_))
            ),
            "the actual source consumer must refuse a different checked target selection"
        );
        assert_eq!(self.state.residency(), residency);
        assert_eq!(
            self.state.public_visibility_snapshot_in(scope).unwrap(),
            before
        );
        self.state
            .resolve_native_turn_in(scope, code, plan)
            .expect("honest checked target resolves its own physical current source");
        assert_eq!(self.state.residency(), residency);
        assert_eq!(
            self.state.public_visibility_snapshot_in(scope).unwrap(),
            before
        );
    }

    /// Lifetime `(functions, code_bytes)` of Cranelift work this session's
    /// prepared installs have caused; `None` before bootstrap. Diff across a turn to attribute that
    /// turn's code generation.
    #[must_use]
    pub fn codegen_totals(&self) -> Option<(u64, u64)> {
        self.state.codegen_totals()
    }

    /// Prepared old-space bytes as of the last successful between-turn
    /// collection, or `None` before bootstrap.
    #[must_use]
    pub fn old_bytes(&self) -> Option<usize> {
        self.state.old_bytes()
    }

    /// Current old-space allocation, not the last collection's live-byte count.
    #[must_use]
    pub fn current_old_bytes(&self) -> Option<usize> {
        self.state.current_old_bytes()
    }

    /// Bounded entry observations survive a process loss inside the next phase.
    /// These are heap/code gauges, not process RSS or a traversal of native facts.
    fn observe_native_phase(&self, phase: &'static str) {
        if !tracing::enabled!(target: "exomonad_harness::timing", tracing::Level::DEBUG) {
            return;
        }
        let heap = self.state.heap_stats();
        let residency = self.state.residency();
        let codegen = self.state.codegen_totals();
        tracing::debug!(target: "exomonad_harness::timing",
            timing_kind = "native_phase_snapshot", schema = 1_u64, phase,
            pid = std::process::id(),
            current_old_bytes = self.state.current_old_bytes(),
            last_major_live_old_bytes = heap.filter(|stats| stats.gc_count > 0).map(|stats| stats.live_bytes),
            major_collections = heap.map(|stats| stats.gc_count),
            native_code_bytes = codegen.map(|(_, bytes)| bytes),
            programs = residency.map(|counts| counts.programs),
            block_words = residency.map(|counts| counts.block_words),
            persistent_roots = residency.map(|counts| counts.persistent_roots),
            "native phase snapshot");
    }

    /// Mint a [`ValueHandle`] over the declared live payload of the frame
    /// parked on `hole` (the payload never bridges to a
    /// data `HaskellValue`; the `Send` handle is how it is passed around and
    /// eventually DELIVERED into a sibling hole via [`Self::resume_handle`]).
    /// The frame stays parked; the handle is owned by the frame's realm.
    /// `None` when `hole` is not parked or its frame holds no untaken live
    /// payload.
    pub fn live_payload_handle(
        &mut self,
        hole: &str,
    ) -> Result<Option<RootCustody>, ResidentError> {
        self.settle_dropped_custody();
        let Some(entry) = self.parked.iter().find(|entry| entry.name == hole) else {
            return Ok(None);
        };
        let id = entry.id;
        let provenance = Arc::clone(&entry.provenance);
        let handle = match self.state.prepared_mut() {
            Some(engine) => engine.live_payload_handle(id)?,
            None => return Ok(None),
        };
        Ok(handle
            .map(|handle| RootCustody::new(handle, Arc::clone(&self.custody_cleanup), provenance)))
    }

    /// [`Self::live_payload_handle`]'s sibling for a result that must outlive
    /// the frame's OWN realm: mint the handle owned by `realm` instead (a
    /// green thread's `AsyncDoneWith` payload, owned by the SESSION's realm
    /// so a waiter's handle survives the thread's own resource scope later closing —
    /// see [`ResidentSession::run_rooted_entry`]). Same
    /// frame-stays-parked semantics; `None` under the same conditions.
    /// Returns a [`RootCustody`] token, exactly as [`Self::live_payload_handle`]
    /// does: minting under a different resource scope changes WHO owns the root, never
    /// whether the handle needs consuming exactly once.
    pub fn live_payload_handle_owned_by(
        &mut self,
        hole: &str,
        realm: RealmId,
    ) -> Result<Option<RootCustody>, ResidentError> {
        self.settle_dropped_custody();
        let Some(entry) = self.parked.iter().find(|entry| entry.name == hole) else {
            return Ok(None);
        };
        let id = entry.id;
        let provenance = Arc::clone(&entry.provenance);
        let handle = match self.state.prepared_mut() {
            Some(engine) => match engine.live_payload_handle_owned_by(id, realm)? {
                Some(handle) => handle,
                None => return Ok(None),
            },
            None => return Ok(None),
        };
        tracing::debug!(
            hole,
            frame = ?id,
            owner = ?realm,
            ?handle,
            "claimed parked live payload"
        );
        Ok(Some(RootCustody::new(
            handle,
            Arc::clone(&self.custody_cleanup),
            provenance,
        )))
    }

    /// Capture only a ScopeRun/AsyncSpawn callback from its exact parked
    /// parent. Validation precedes taking the live payload from the engine.
    pub fn capture_child_callback(
        &mut self,
        hole: &ResidentHole,
        realm: RealmId,
        relationship: ChildBorrowKind,
    ) -> Result<Option<RootCustody>, ResidentError> {
        let Some(parent) = self
            .parked
            .iter()
            .find(|entry| entry.name == hole.cont_id())
        else {
            return Ok(None);
        };
        if self.parked_realm(hole) != Some(realm) {
            return Err(SessionError::from(super::SessionTransitionReason::ScopeRevoked).into());
        }
        if let HoleCheckedAuthority::BorrowedChild(issuer) = &parent.seed.checked {
            self.validate_child_callback(issuer)?;
        }
        let child = ChildCallbackCustody {
            parent: parent.id,
            lexical_scope: parent.seed.lexical_scope,
            parent_realm: realm,
            relationship,
            checked: parent.seed.checked.child_borrow(relationship),
        };
        self.validate_child_callback(&child)?;
        let mut custody = self.live_payload_handle_owned_by(hole.cont_id(), realm)?;
        if let Some(custody) = &mut custody {
            custody.child_borrow = Some(child);
        }
        Ok(custody)
    }

    fn validate_child_callback(&self, child: &ChildCallbackCustody) -> Result<(), ResidentError> {
        if !self.state.scope_tree().is_live(child.lexical_scope) {
            return Err(SessionError::from(super::SessionTransitionReason::ScopeRevoked).into());
        }
        if child.relationship == ChildBorrowKind::SynchronousScope
            && !self.parked.iter().any(|parent| {
                parent.id == child.parent
                    && parent.seed.lexical_scope == child.lexical_scope
                    && self.parked_realm_named(&parent.name) == Some(child.parent_realm)
            })
        {
            return Err(SessionError::from(super::SessionTransitionReason::WrongPhase).into());
        }
        if let Some(checked) = &child.checked {
            checked.validate(&self.state)?;
        }
        Ok(())
    }

    /// Authenticate registration and capture its live receiver in one checkout.
    /// Refusal leaves the frame parked and creates no receiver root. Observed
    /// site metadata alone never grants completion authority.
    pub fn capture_request_receiver_entry(
        &mut self,
        hole: &ResidentHole,
        site: i64,
        realm: RealmId,
    ) -> Result<RequestReceiverEntry, ResidentError> {
        let site =
            u64::try_from(site).map_err(|_| ResidentError::InvalidRequestReceiverSite { site })?;
        let entry = self
            .parked
            .iter()
            .find(|entry| entry.name == hole.cont_id())
            .ok_or_else(|| ResidentError::WrongContinuation {
                attempted: hole.cont_id().to_owned(),
                pending: self.parked.iter().map(|entry| entry.name.clone()).collect(),
            })?;
        let id = entry.id;
        let provenance = &entry.provenance;
        let actual = self.state.parked_realm(id);
        if actual != Some(realm) {
            return Err(ResidentError::RequestReceiverRealmMismatch {
                expected: realm,
                actual,
            });
        }
        if !provenance.has_completion_site(site) {
            return Err(ResidentError::UnissuedRequestReceiverSite {
                site,
                issued: provenance.completion_site_ids(),
                observation: provenance.site(site).cloned().map(Box::new),
            });
        }
        let custody = self
            .live_payload_handle_owned_by(hole.cont_id(), realm)?
            .ok_or_else(|| ResidentError::MissingRequestReceiverEntry {
                hole: hole.cont_id().to_owned(),
            })?;
        Ok(RequestReceiverEntry { custody, realm })
    }

    fn authenticated_parked_site(
        &self,
        continuation: &str,
        expected_site: Option<u64>,
    ) -> Result<AuthenticatedParkedSite<'_>, ResidentError> {
        let invalid = |reason| ResidentError::InvalidActivationInput {
            site: expected_site.unwrap_or(0),
            reason,
        };
        let entry = self
            .parked
            .iter()
            .find(|entry| entry.name == continuation)
            .ok_or_else(|| invalid(ActivationInputRefusal::MissingContinuation))?;
        let site = self
            .state
            .prepared()
            .and_then(|engine| engine.parked_site(entry.id))
            .ok_or_else(|| invalid(ActivationInputRefusal::MissingParkedSite))?;
        if expected_site.is_some_and(|expected| expected != site) {
            return Err(invalid(ActivationInputRefusal::SiteMismatch {
                actual: site,
            }));
        }
        let interfaces = entry
            .provenance
            .authenticated_inputs
            .get(&site)
            .ok_or(ResidentError::UnauthenticatedActivationInputWitness { site })?;
        interfaces.execution.require_complete(site)?;
        let metadata =
            entry
                .provenance
                .sites
                .get(&site)
                .ok_or(ResidentError::InvalidActivationInput {
                    site,
                    reason: ActivationInputRefusal::MissingSiteMetadata,
                })?;
        Ok(AuthenticatedParkedSite {
            site,
            metadata,
            interfaces,
            original_sources: &entry.provenance.original_sources,
        })
    }

    /// Capture the live payload and its input type from the same original
    /// parked request. The affine token retains the requesting program's
    /// provenance independently of the actor that will mount the value.
    pub fn capture_activation_input(
        &mut self,
        hole: &ResidentHole,
        realm: RealmId,
        site: u64,
    ) -> Result<RuntimeActivationInput, ResidentError> {
        let invalid = |reason| ResidentError::InvalidActivationInput { site, reason };
        let parked = self.authenticated_parked_site(hole.cont_id(), Some(site))?;
        let original_source = parked.original_sources.require_unique(site)?;
        let layout = parked
            .metadata
            .request_input_layout()
            .map_err(|error| match error {
                crate::RequestInputLayoutError::WitnessArity { .. }
                | crate::RequestInputLayoutError::MissingWitness { .. } => {
                    ResidentError::MissingActivationInputWitness { site }
                }
                other => invalid(ActivationInputRefusal::RequestLayout(other)),
            })?;
        let input_type_witness = layout.input().clone();
        let input_type = input_type_witness.signature().presentation().to_owned();
        let signatures = layout.signatures().clone();
        let progress_type_witness = layout.progress().map(|witness| Arc::new(witness.clone()));
        let interfaces = parked.interfaces;
        let execution_owner = interfaces.execution.require_unique(site)?;
        let original_execution = execution_owner.evidence.clone();
        let type_evidence = self
            .state
            .prepared()
            .and_then(|engine| engine.request_site_type_evidence(site))
            .ok_or_else(|| invalid(ActivationInputRefusal::MissingSiteTypeEvidence))?
            .authenticate_request_types(signatures, &interfaces.types)
            .map_err(SessionError::Compile)?;
        let prototype =
            tidepool_toolchain::checked_cell::ExactHostBindingPrototype::from_original_input(
                input_type_witness.clone(),
                interfaces.types.clone(),
            )
            .map_err(SessionError::Compile)?;
        let renderer_owner = execution_owner
            .display_owner(&prototype)
            .map_err(SessionError::Compile)?;
        let custody = self
            .live_payload_handle_owned_by(hole.cont_id(), realm)?
            .ok_or_else(|| invalid(ActivationInputRefusal::MissingLivePayload))?;
        Ok(RuntimeActivationInput {
            original_source,
            site,
            input_type,
            type_evidence: Arc::new(type_evidence),
            input_type_witness: Arc::new(input_type_witness),
            prototype,
            original_execution,
            renderer_owner,
            progress_type_witness,
            custody,
        })
    }

    /// Read progress authority from the actual parked frame, never from a
    /// caller-supplied site number or an erased runtime representation.
    pub fn progress_type_witness(
        &mut self,
        continuation: &str,
    ) -> Result<Arc<tidepool_toolchain::checked_cell::CanonicalInputTypeWitness>, ResidentError>
    {
        let parked = self.authenticated_parked_site(continuation, None)?;
        Ok(Arc::new(parked.singleton_input()?.clone()))
    }

    pub fn capture_progress_publication(
        &mut self,
        hole: &ResidentHole,
        realm: RealmId,
    ) -> Result<RuntimeProgressPublication, ResidentError> {
        let type_witness = self.progress_type_witness(hole.cont_id())?;
        let custody = self
            .live_payload_handle_owned_by(hole.cont_id(), realm)?
            .ok_or(ResidentError::InvalidActivationInput {
                site: 0,
                reason: ActivationInputRefusal::MissingLivePayload,
            })?;
        Ok(RuntimeProgressPublication {
            custody,
            type_witness,
        })
    }

    /// Authenticate all input, progress and reply obligations at this exact parked submission.
    pub fn request_submission_layout(
        &self,
        site: u64,
        hole: &ResidentHole,
    ) -> Result<crate::RequestInputLayout<'_>, ResidentError> {
        let parked = self.authenticated_parked_site(hole.cont_id(), Some(site))?;
        parked.metadata.request_input_layout().map_err(|error| {
            ResidentError::InvalidActivationInput {
                site,
                reason: ActivationInputRefusal::RequestLayout(error),
            }
        })
    }

    /// An observer's own parked typed helper issues its expected result type.
    pub fn result_type_witness(
        &mut self,
        continuation: &str,
    ) -> Result<Arc<tidepool_toolchain::checked_cell::CanonicalInputTypeWitness>, ResidentError>
    {
        self.progress_type_witness(continuation)
    }

    /// Actor admission reads its singleton exit type from the exact original
    /// carrier retained by the parked frame.
    pub fn original_result_type_witness(
        &mut self,
        site: u64,
        hole: &ResidentHole,
    ) -> Result<Arc<tidepool_toolchain::checked_cell::CanonicalInputTypeWitness>, ResidentError>
    {
        let parked = self.authenticated_parked_site(hole.cont_id(), Some(site))?;
        Ok(Arc::new(parked.singleton_input()?.clone()))
    }

    pub fn capture_result_publication(
        &mut self,
        hole: &ResidentHole,
        site: u64,
        realm: RealmId,
    ) -> Result<RuntimeResultPublication, ResidentError> {
        let invalid = |reason| ResidentError::InvalidActivationInput { site, reason };
        if realm != RealmId::ROOT {
            return Err(invalid(ActivationInputRefusal::ResultRealm));
        }
        let entry = self
            .parked
            .iter()
            .find(|entry| entry.name == hole.cont_id())
            .ok_or_else(|| invalid(ActivationInputRefusal::MissingContinuation))?;
        let (actual, input) = self
            .state
            .prepared_mut()
            .and_then(|engine| engine.parked_capture_site(entry.id))
            .ok_or_else(|| invalid(ActivationInputRefusal::MissingCaptureSite))?;
        if actual != site {
            return Err(invalid(ActivationInputRefusal::SiteMismatch { actual }));
        }
        let parked = self.authenticated_parked_site(hole.cont_id(), Some(site))?;
        let type_witness = Arc::new(parked.canonical_input(input)?.clone());
        let custody = self
            .live_payload_handle_owned_by(hole.cont_id(), RealmId::ROOT)?
            .ok_or_else(|| invalid(ActivationInputRefusal::MissingLivePayload))?;
        Ok(RuntimeResultPublication {
            custody,
            type_witness,
        })
    }

    pub fn export_result(
        &mut self,
        publication: RuntimeResultPublication,
    ) -> Result<RuntimeResultParcel, ResidentError> {
        Ok(RuntimeResultParcel {
            parcel: self.export_custody(publication.custody)?,
            type_witness: publication.type_witness,
        })
    }

    pub fn export_result_shared(
        &mut self,
        publication: &RuntimeResultPublication,
    ) -> Result<RuntimeResultParcel, ResidentError> {
        Ok(RuntimeResultParcel {
            parcel: self.export_shared(&publication.custody)?,
            type_witness: publication.type_witness.clone(),
        })
    }

    pub fn import_result(
        &mut self,
        parcel: RuntimeResultParcel,
    ) -> Result<RuntimeResultPublication, ResidentError> {
        Ok(RuntimeResultPublication {
            custody: self.import_parcel(parcel.parcel, RealmId::ROOT)?,
            type_witness: parcel.type_witness,
        })
    }

    /// Transfer a rooted value to another runtime resource scope.
    ///
    /// This is the ownership operation used when a live value outlives the
    /// scope that produced it, such as a queued message or detached child.
    /// The value and handle identity are unchanged; only the scope responsible
    /// for eventual cleanup changes.
    pub fn rehome_custody(
        &mut self,
        custody: RootCustody,
        owner: RealmId,
    ) -> Result<RootCustody, ResidentError> {
        custody.checked_handle(&self.custody_cleanup)?;
        self.settle_dropped_custody();
        let transfer = custody.into_transfer();
        let handle = transfer.handle;
        let moved = self
            .state
            .prepared_mut()
            .is_some_and(|engine| engine.rehome_handle(handle, owner));
        if !moved {
            return Err(ResidentError::Run(RuntimeError::Jit(EffectError::Handler(
                format!("cannot transfer {handle:?}: handle is not live on this machine"),
            ))));
        }
        Ok(transfer.into_custody())
    }

    /// Export the value `custody` roots as a detached [`ResidentParcel`] another
    /// session's machine (sharing this run's [`tidepool_codegen::prepared_program::ImageRegistry`])
    /// can import -- the session-layer half of a value crossing two
    /// [`ResidentSession`]s. Consumes the custody: the export itself is a
    /// non-consuming read of the machine (`PreparedEngine::export_parcel`,
    /// like `inspect_retained`), so once the parcel is safely out this
    /// releases the original handle; the parcel then owns the exported value.
    pub fn export_custody(
        &mut self,
        custody: RootCustody,
    ) -> Result<ResidentParcel, ResidentError> {
        self.settle_dropped_custody();
        custody.checked_handle(&self.custody_cleanup)?;
        let transfer = custody.into_transfer();
        let handle = transfer.handle;
        let Some(engine) = self.state.prepared_mut() else {
            return Err(ResidentError::Run(RuntimeError::Jit(EffectError::Handler(
                format!("cannot export {handle:?}: the prepared machine is not installed"),
            ))));
        };
        let parcel = engine.export_parcel(handle)?;
        let released = engine.discard_handle(handle);
        debug_assert!(
            released,
            "a handle just exported must still be live to release"
        );
        let provenance = Arc::clone(&transfer.provenance);
        transfer.commit();
        Ok(ResidentParcel {
            native: parcel,
            provenance,
        })
    }

    /// Export the value `custody` roots as a detached [`ResidentParcel`], WITHOUT
    /// consuming or releasing `custody` -- the borrowing counterpart to
    /// [`Self::export_custody`], for a value more than one destination
    /// machine may need to import independently (a request's published
    /// progress snapshot, read by however many observers poll it, is the
    /// motivating case). `PreparedEngine::export_parcel` is already a
    /// non-consuming read of the machine (see [`Self::export_custody`]'s own
    /// doc); this only differs by skipping the `discard_handle` after it, so
    /// the root stays live here for the next caller to export again.
    pub fn export_shared(
        &mut self,
        custody: &RootCustody,
    ) -> Result<ResidentParcel, ResidentError> {
        self.settle_dropped_custody();
        custody.checked_handle(&self.custody_cleanup)?;
        let Some(handle) = custody.handle else {
            unreachable!("live custody always contains its handle");
        };
        let Some(engine) = self.state.prepared_mut() else {
            return Err(ResidentError::Run(RuntimeError::Jit(EffectError::Handler(
                format!("cannot export {handle:?}: the prepared machine is not installed"),
            ))));
        };
        Ok(ResidentParcel {
            native: engine.export_parcel(handle)?,
            provenance: Arc::clone(&custody.provenance),
        })
    }

    /// Import the original native value and immutable compiler provenance
    /// under this session's cleanup owner. Imported binding roots retain the
    /// same provenance for later binding capture and cross-session export.
    #[allow(
        clippy::expect_used,
        reason = "exact identities are preflighted and native import mints live handles under this exclusive checkout"
    )]
    pub fn import_parcel(
        &mut self,
        parcel: ResidentParcel,
        owner: RealmId,
    ) -> Result<RootCustody, ResidentError> {
        self.settle_dropped_custody();
        let ResidentParcel {
            native: parcel,
            provenance,
        } = parcel;
        let mut bindings: BTreeMap<SymbolIdentity, ParcelLibraryBinding> = self
            .state
            .prepared()
            .ok_or_else(|| {
                ResidentError::Run(RuntimeError::Jit(EffectError::Handler(
                    "cannot import a parcel: the prepared machine is not installed".into(),
                )))
            })?
            .pending_parcel_import_identities(&parcel)?
            .into_iter()
            .filter_map(|identity| {
                parcel_library_binding(&identity).map(|binding| (identity, binding))
            })
            .collect();
        self.state
            .validate_new_binding_ids(bindings.values().map(|binding| binding.id))?;
        let (handle, imports) = self.state.import_prepared_parcel(parcel, owner)?;
        let engine = self
            .state
            .prepared_mut()
            .expect("the preflighted engine remains installed");
        // Exact imports were checked before native allocation. Adopt their
        // binding handles to ROOT before the caller's realm can close.
        // The native preflight and report enumerate the same missing instance
        // imports, deduplicated by full identity. Consume those original plans;
        // package imports stay rooted by their native installation.
        let resolved: Vec<(SymbolIdentity, ParcelLibraryBinding, PreparedHandle)> = imports
            .into_iter()
            .filter_map(|(identity, imported)| {
                let (identity, binding) = bindings.remove_entry(&identity)?;
                assert!(
                    engine.adopt(imported),
                    "a just-imported binding handle is live"
                );
                Some((identity, binding, imported))
            })
            .collect();
        for (identity, binding, imported) in resolved {
            let ParcelLibraryBinding { id, module } = binding;
            self.state.bind(BindingEntry {
                name: BindingName(identity.occurrence.clone()),
                id,
                module,
                value: BoundValue {
                    handle: imported,
                    identity,
                },
                type_display: None,
                defining_expr: None,
                scope: ScopeId::ROOT,
            }).expect("all library identities preflighted before native import under exclusive checkout");
            self.state
                .record_binding_provenance(id.raw(), Arc::clone(&provenance));
            self.advance_public_visibility(ScopeId::ROOT);
        }
        Ok(RootCustody::new(
            handle,
            Arc::clone(&self.custody_cleanup),
            provenance,
        ))
    }

    /// Resume the turn represented by `hole` by DELIVERING a machine-side
    /// rooted value — the handle's payload feeds the continuation verbatim,
    /// no materialization, closures included. The authored loop receives
    /// closure-valued state transitions this way. Same
    /// validate-before-consume and ground-truth reconciliation as
    /// [`Self::resume`]. The typed hole carries the same binding-completion
    /// obligation as the ordinary value path; handle delivery cannot silently
    /// turn a suspended bind into a plain fragment.
    ///
    /// Takes the [`RootCustody`] token by value — this IS the consuming half
    /// of the owned-handle crossing (see that type's doc): the delivery itself
    /// does not release the handle from the machine's own registry (a resume
    /// is a scope-owned BORROW at the machine layer, same as `observe_handle`),
    /// so without the token nothing at this layer stops a caller from also
    /// mounting the same raw handle. The token is unwrapped once, here, at
    /// the moment its handle is spent.
    pub fn resume_handle(
        &mut self,
        hole: ResidentHole,
        custody: RootCustody,
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
    ) -> Result<ResidentOutcome, ResidentError> {
        self.resume_handle_classified(hole, custody, settlement)
            .map_err(ResidentResumeError::into_inner)
    }

    /// [`Self::resume_handle`] retaining whether the parked frame consumed
    /// the delivered handle before a failure.
    pub fn resume_handle_classified(
        &mut self,
        hole: ResidentHole,
        custody: RootCustody,
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
    ) -> Result<ResidentOutcome, ResidentResumeError> {
        custody
            .checked_handle(&self.custody_cleanup)
            .map_err(ResidentResumeError::Rejected)?;
        self.settle_dropped_custody();
        let cont_id = match hole {
            ResidentHole::Plain(hole) => hole.id,
            ResidentHole::Binding(hole) => hole.id,
            ResidentHole::ProjectedBinding(hole) => hole.id,
        };
        let transfer = custody.into_transfer();
        tracing::debug!(
            continuation = %cont_id,
            handle = ?transfer.handle,
            actor_scope = ?self.run_context.lexical_scope,
            actor_realm = ?self.run_context.resource_scope,
            "resuming resident continuation with rooted value"
        );
        let provenance = Arc::clone(&transfer.provenance);
        let result = self.reenter(
            &cont_id,
            ResidentResumeInput::Handle(transfer.handle),
            Some(&provenance),
            settlement,
        );
        if result.is_ok() {
            transfer.commit();
        }
        result
    }

    /// Scoped read-only query: the binding `name` resolves to as seen FROM
    /// `scope` — its own frame first, then each ancestor up to its lexical
    /// root, so a child reads a parent's mounts and a local mount shadows an
    /// inherited one. A plain existence/identity probe for callers that need
    /// to know what `name` is bound to without mounting anything.
    pub fn current_binding_in(
        &self,
        scope: ScopeId,
        name: &str,
    ) -> Option<(SessionVarId, SessionModule, ValueTier, Option<String>)> {
        let entry = self.state.resolve_in(scope, name)?;
        let tier = ValueTier::RetainOpaque;
        Some((entry.id, entry.module, tier, entry.type_display.clone()))
    }

    /// Capture the originating request's canonical type graph before its
    /// input leaves this machine session.
    pub fn request_site_type_evidence(
        &mut self,
        site: u64,
    ) -> Option<super::prepared::SiteTypeEvidence> {
        self.state.prepared_mut()?.request_site_type_evidence(site)
    }

    /// Match the captured request graph to this machine's access site.
    pub fn request_scope_types_match(
        &mut self,
        request: &super::prepared::SiteTypeEvidence,
        access_site: u64,
    ) -> Result<bool, PreparedRuntimeError> {
        match self.state.prepared_mut() {
            Some(engine) => engine
                .request_scope_types_match(request, access_site)
                .map_err(|source| PreparedRuntimeError::RequestScopeTypeEvidence {
                    site: access_site,
                    source,
                }),
            None => Ok(false),
        }
    }

    /// Bind the original rooted input under its fresh compiler type interface.
    /// All filesystem work precedes the affine reservation/root consumption.
    pub fn mount_activation_input(
        &mut self,
        owner: RuntimeActivationInputAdmission,
        interface: Arc<tidepool_toolchain::checked_cell::ExactHostBindingInterface>,
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
    ) -> Result<MountedActivationInput, ResidentError> {
        let private = owner.private.clone();
        self.mount_activation_input_impl(
            owner,
            interface,
            settlement,
            private
                .as_ref()
                .map(|(execution, snapshot)| (execution, snapshot)),
        )
    }

    /// Mount a request input into the exact current private preparation.
    pub fn mount_activation_input_for_execution(
        &mut self,
        owner: RuntimeActivationInputAdmission,
        interface: Arc<tidepool_toolchain::checked_cell::ExactHostBindingInterface>,
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
        execution: &Arc<super::PrivateExecutionAdmission>,
        snapshot: &Arc<super::PrivatePreparationSnapshot>,
    ) -> Result<MountedActivationInput, ResidentError> {
        if owner
            .private
            .as_ref()
            .is_none_or(|(original_execution, original_snapshot)| {
                !Arc::ptr_eq(original_execution, execution)
                    || !Arc::ptr_eq(original_snapshot, snapshot)
            })
        {
            return Err(SessionError::StaleStagedDeclaration.into());
        }
        self.mount_activation_input(owner, interface, settlement)
    }

    fn mount_activation_input_impl(
        &mut self,
        owner: RuntimeActivationInputAdmission,
        interface: Arc<tidepool_toolchain::checked_cell::ExactHostBindingInterface>,
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
        private: Option<(
            &Arc<super::PrivateExecutionAdmission>,
            &Arc<super::PrivatePreparationSnapshot>,
        )>,
    ) -> Result<MountedActivationInput, ResidentError> {
        self.settle_dropped_custody();
        let reservation = &owner.reservation;
        let scope = reservation.scope;
        let generation = reservation.generation;
        let invalid = |reason| ResidentError::InvalidActivationInput {
            site: owner.input.site,
            reason,
        };
        if !Arc::ptr_eq(&owner.input.custody.cleanup.0, &self.custody_cleanup) {
            return Err(ResidentError::ForeignCustody);
        }
        self.state
            .validate_binding_interface(reservation, &interface)?;
        if self.run_context != owner.run_context {
            return Err(invalid(ActivationInputRefusal::ContextChanged));
        }
        if interface.purpose()
            != tidepool_toolchain::checked_cell::BindingInterfacePurpose::OriginalLiveInput
        {
            return Err(invalid(ActivationInputRefusal::InterfacePurpose));
        }
        if !Arc::ptr_eq(interface.prototype(), &owner.input.prototype) {
            return Err(invalid(ActivationInputRefusal::InterfacePrototype));
        }
        let witnessed = interface
            .original_input_type()
            .ok_or_else(|| invalid(ActivationInputRefusal::MissingInterfaceWitness))?;
        if owner.input.input_type_witness.as_ref() != witnessed
            || owner.input.input_type_witness.metadata_digest() != witnessed.metadata_digest()
        {
            return Err(ResidentError::ActivationInputTypeMismatch {
                site: owner.input.site,
                original: owner.input.input_type_witness.commitment(),
                compiled: witnessed.commitment(),
            });
        }
        let binder =
            super::turn::decode_bound_binder(interface.binder()).map_err(SessionError::Compile)?;
        if binder.name != reservation.binding
            || binder.module != SessionModule::val(generation).module_name()
            || binder.var_id != session_var_id(&binder.module, &binder.name)
            || binder.host_authority.is_some()
        {
            return Err(invalid(ActivationInputRefusal::BinderIdentity));
        }
        let binding = SessionVarId::from_extract(binder.var_id);
        let private_before = private
            .map(|(execution, snapshot)| {
                execution.ensure_snapshot_current(snapshot)?;
                if scope != execution.private_scope() {
                    return Err(SessionError::StaleStagedDeclaration);
                }
                let association = self
                    .state
                    .lib()
                    .tips
                    .get(&scope)
                    .and_then(|tip| tip.inspection_world.live())
                    .filter(|association| Arc::ptr_eq(association, snapshot.association()))
                    .cloned()
                    .ok_or(SessionError::StaleStagedDeclaration)?;
                Ok(association)
            })
            .transpose()?;
        self.state.validate_new_binding_ids([binding])?;
        self.state.validate_binding_interface_target(reservation)?;
        let raw = owner
            .input
            .custody
            .handle
            .ok_or_else(|| invalid(ActivationInputRefusal::ReleasedHandle))?;
        let handle = self
            .state
            .require_prepared()?
            .prepared_handle_of(raw)
            .ok_or_else(|| invalid(ActivationInputRefusal::ReleasedHandle))?;
        let staged = self
            .state
            .stage_checked_value_interface(interface.value_interface_certificate())?;
        self.state.validate_staged_value_interface(&staged)?;
        // Epoch fencing does not observe invocation or resource cancellation.
        // A cancellation after transfer is handled by the existing child scope.
        if self.state.mount_cancelled(self.run_context.resource_scope) {
            return Err(PreparedRuntimeError::Cancelled.into());
        }
        self.admit_original_source_work_in(&owner.input.original_source, scope)?;
        let target = self
            .state
            .source_lease_in(scope)
            .map_err(SessionError::SourceAdmission)?;
        let prepared_write = match private {
            Some((execution, _)) => Some(super::PendingHostValueWrite::prepare_activation_mount(
                &self.state,
                execution.clone(),
                &binder,
                interface.clone(),
                private_before
                    .as_ref()
                    .expect("validated private activation")
                    .clone(),
            )?),
            None => None,
        };
        let mut pending = private
            .map(|(execution, _)| {
                execution
                    .register_pending_host(binding, super::admission::PendingHostKind::Visible)?;
                Ok::<_, SessionError>(PendingActivationMount {
                    execution: execution.clone(),
                    binding,
                    mounted: false,
                })
            })
            .transpose()?;
        owner
            .input
            .original_source
            .with_open_target(&target, || {
                self.state
                    .consume_binding_interface(reservation, &interface)
            })
            .map_err(SessionError::SourceAdmission)??;
        let binding_capture = self
            .mount_activation_binding_prepared(
                scope,
                &binder,
                generation,
                reservation,
                owner.input.custody,
                staged,
                settlement,
                private.map(|(execution, _)| PrivateHostBinding::Visible(execution)),
            )
            .map_err(|source| ResidentError::ActivationInputConsumed {
                binding,
                source: Box::new(source),
            })?;
        if let Some(pending) = pending.as_mut() {
            pending.mounted = true;
        }
        if let Some(prepared_write) = prepared_write {
            let before = private_before.expect("validated private activation");
            let HostBindingCapture::Private(binding_commit) = binding_capture else {
                self.retire_binding_owner_settled(binding);
                if let Some((execution, _)) = private {
                    execution
                        .settle_pending_host(binding, super::admission::PendingHostKind::Visible)?;
                }
                return Err(ResidentError::ActivationInputConsumed {
                    binding,
                    source: Box::new(ResidentError::UnsupportedCheckedTurn),
                });
            };
            let binding_snapshot = binding_commit.snapshot;
            let key = self
                .state
                .compile_view_key_in(scope)
                .expect("private bind reserved its binding and visibility counters");
            let after = Arc::new(super::inspection::InspectionWorldAssociation {
                base: super::inspection::InspectionWorldBase {
                    key,
                    binding_snapshot,
                    ..before.base.clone()
                },
                world: before.world.clone(),
            });
            self.state
                .lib_mut()
                .tips
                .get_mut(&scope)
                .expect("committed activation retains its private association")
                .inspection_world
                .install(after.clone());
            let write = prepared_write.committed(handle.raw().0, after);
            // This exact owner exists before acceptance or any later refusal.
            // Drop transfers unresolved cleanup to the resident queue.
            let mut lease = self.retain_private_host_binding(write);
            lease
                .accept()
                .map_err(|source| ResidentError::ActivationMountCommitted {
                    binding,
                    source: Box::new(source.into()),
                })?;
        }
        let visibility = self
            .state
            .public_visibility_snapshot_in(scope)
            .ok_or_else(|| ResidentError::ActivationMountCommitted {
                binding,
                source: Box::new(SessionError::DeadScope(scope).into()),
            })?;
        Ok(MountedActivationInput {
            original_source: owner.input.original_source,
            interface,
            original_execution: owner.input.original_execution,
            renderer_owner: owner.input.renderer_owner,
            binding,
            scope,
            handle,
            visibility,
            run_context: self.run_context,
        })
    }

    /// Build and mount a compiler-typed JSON value without putting the
    /// payload into generated Haskell source. `binder` is the one binder the
    /// compiler produced for the payload-independent `Aeson.Value` interface;
    /// its `Val.G<gen>` module remains the sole type authority.
    pub fn mount_json_binding_in(
        &mut self,
        scope: ScopeId,
        binder: &BoundBinder,
        gen: Generation,
        code: TurnCode<'_>,
        value: &serde_json::Value,
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
    ) -> Result<(), ResidentError> {
        refuse_checked_turn(&code)?;
        self.settle_dropped_custody();
        let representation = self.validate_compiled_mount_target(
            scope,
            binder,
            gen,
            &code,
            HostBindingType::JSON_VALUE,
        )?;
        self.mount_host_value_in(
            scope,
            binder,
            gen,
            code,
            |engine, realm, _| representation.build(engine, realm, HostPayload::Json(value)),
            settlement,
        )
    }

    /// The `Text` sibling of [`Self::mount_json_binding_in`]. It is for host
    /// strings whose compiler-produced binder has type `Text`; the UTF-8
    /// bytes stream directly into the same managed builder and never become a
    /// Haskell source literal.
    pub fn mount_text_binding_in(
        &mut self,
        scope: ScopeId,
        binder: &BoundBinder,
        gen: Generation,
        code: TurnCode<'_>,
        text: &str,
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
    ) -> Result<(), ResidentError> {
        refuse_checked_turn(&code)?;
        self.settle_dropped_custody();
        let representation =
            self.validate_compiled_mount_target(scope, binder, gen, &code, HostBindingType::TEXT)?;
        self.mount_host_value_in(
            scope,
            binder,
            gen,
            code,
            |engine, realm, _| representation.build(engine, realm, HostPayload::Text(text)),
            settlement,
        )
    }

    /// Build and mount a compiler-typed structural host value. The caller's
    /// compiler-issued binder and constructor table are the type authority;
    /// the host value is never rendered as Haskell source.
    pub fn mount_typed_binding_in<T>(
        &mut self,
        scope: ScopeId,
        binder: &BoundBinder,
        gen: Generation,
        code: TurnCode<'_>,
        expected: HostBindingType,
        value: &T,
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
    ) -> Result<(), ResidentError>
    where
        T: tidepool_bridge::ToHaskell,
    {
        refuse_checked_turn(&code)?;
        self.settle_dropped_custody();
        self.validate_compiled_mount_target(scope, binder, gen, &code, expected)?;
        self.mount_host_value_in(
            scope,
            binder,
            gen,
            code,
            |engine, realm, table| engine.build_host_value(realm, value, table),
            settlement,
        )
    }

    /// Retain a prototype only from this machine's original checked host mount.
    pub fn retain_host_binding_prototype(
        &mut self,
        carrier: &HostCarrier,
    ) -> Result<(), ResidentError> {
        let (admission, _) = carrier.checked_binding()?;
        if !admission.prefix().admission().belongs_to(&self.state) {
            return Err(ResidentError::UnsupportedCheckedTurn);
        }
        let compiler = carrier.type_owner()?.clone();
        let code = carrier
            .code()
            .into_host_prototype()
            .map_err(SessionError::Compile)?;
        let receipt = admission.prefix().admission().host_prototype_receipt()?;
        let prototype = Arc::new(HostBindingPrototype {
            request: carrier.image_request()?.for_prototype(),
            compiler,
            code: Arc::new(code),
            representation: carrier.representation,
            authority_digest: receipt.authority_digest,
            _source_owner: receipt.source,
        });
        self.host_binding_prototypes
            .retain(|old| old.representation.host_type() != prototype.representation.host_type());
        self.host_binding_prototypes.push(prototype);
        Ok(())
    }

    pub fn host_binding_prototype(
        &self,
        expected: HostBindingType,
        authority_digest: [u8; 32],
    ) -> Option<Arc<HostBindingPrototype>> {
        self.host_binding_prototypes
            .iter()
            .find(|prototype| {
                prototype.representation.host_type() == expected
                    && prototype.authority_digest == authority_digest
            })
            .cloned()
    }

    pub fn admit_host_binding_interface(
        &mut self,
        scope: ScopeId,
        binding: String,
        prototype: Arc<HostBindingPrototype>,
    ) -> Result<Arc<super::RuntimeHostBindingAdmission>, ResidentError> {
        self.settle_dropped_custody();
        if self.run_context.lexical_scope != scope
            || !self
                .host_binding_prototypes
                .iter()
                .any(|original| Arc::ptr_eq(original, &prototype))
        {
            return Err(ResidentError::UnsupportedCheckedTurn);
        }
        self.state
            .admit_host_binding_interface(scope, binding, prototype)
            .map_err(ResidentError::Session)
    }

    pub fn admit_private_host_binding_interface(
        &mut self,
        preparation: Arc<super::PrivateHostCarrierPreparation>,
        binding: String,
        prototype: Arc<HostBindingPrototype>,
    ) -> Result<Arc<super::RuntimeHostBindingAdmission>, ResidentError> {
        self.settle_dropped_custody();
        if self.run_context.lexical_scope != preparation.scope()
            || !self
                .host_binding_prototypes
                .iter()
                .any(|original| Arc::ptr_eq(original, &prototype))
        {
            return Err(ResidentError::UnsupportedCheckedTurn);
        }
        self.state
            .admit_private_host_binding_interface(preparation, binding, prototype)
            .map_err(ResidentError::Session)
    }

    fn mount_host_interface_input(
        &mut self,
        carrier: &PreparedHostCarrier,
        payload: HostPayload<'_>,
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
        private_input: Option<PrivateHostBinding<'_>>,
    ) -> Result<(super::PendingHostValueWrite, HostBindingCapture), ResidentError> {
        let HostCarrierOrigin::Interface {
            admission,
            binder,
            proof,
        } = &carrier.origin
        else {
            return Err(ResidentError::UnsupportedCheckedTurn);
        };
        if !carrier.representation.matches_payload(&payload)
            || self.run_context.lexical_scope != admission.scope
        {
            return Err(ResidentError::UnsupportedCheckedTurn);
        }
        self.validate_host_mount_geometry(admission.scope, binder, admission.generation)?;
        let staged = self
            .state
            .stage_checked_value_interface(proof.value_interface_certificate())?;
        self.state.validate_staged_value_interface(&staged)?;
        if self.state.mount_cancelled(self.run_context.resource_scope) {
            return Err(PreparedRuntimeError::Cancelled.into());
        }
        self.state
            .consume_host_binding_interface(admission, proof)?;
        let representation = carrier.representation;
        let binding_capture = self.mount_host_value_with_interface_in(
            admission.scope,
            binder,
            admission.generation,
            carrier.code(),
            Some((
                HostBindingInstall {
                    reservation: HostBindingReservation::Interface(admission),
                    interface: staged,
                    private_input,
                },
                &carrier.images.0,
            )),
            move |engine, realm, _| representation.build(engine, realm, payload),
            settlement,
        )?;
        match super::PendingHostValueWrite::mounted_host_interface(
            &self.state,
            admission.scope,
            binder,
            proof.clone(),
        ) {
            Ok(write) => Ok((write, binding_capture)),
            Err(error) => {
                self.retire_failed_host_capture(
                    admission.scope,
                    SessionVarId::from_extract(binder.var_id),
                    binding_capture,
                )?;
                self.reap_evicted_stub_sources_in(&admission.session_root);
                Err(error.into())
            }
        }
    }

    /// Mount a checked host value through its original native/interface owner.
    pub fn mount_checked_host_input(
        &mut self,
        carrier: &PreparedHostCarrier,
        payload: HostPayload<'_>,
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
    ) -> Result<super::PendingHostValueWrite, ResidentError> {
        self.settle_dropped_custody();
        let (write, capture) =
            self.mount_checked_host_input_settled(carrier, payload, settlement, None)?;
        capture.require_ordinary()?;
        Ok(write)
    }

    /// Install an explicit input atomically as a never-visible private carrier.
    /// The original pending write carries the actual World/key transition.
    pub fn mount_private_hidden_host_input(
        &mut self,
        execution: &Arc<super::PrivateExecutionAdmission>,
        carrier: &PreparedHostCarrier,
        payload: HostPayload<'_>,
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
    ) -> Result<PrivateHostBindingLease, ResidentError> {
        let write = self.mount_private_host_input(execution, carrier, payload, settlement, true)?;
        Ok(self.retain_private_host_binding(write))
    }

    /// Install an accepted visible host value through the original private
    /// execution. Its compiler row remains separate until acceptance and final
    /// publication projects it into the public World.
    pub fn mount_private_visible_host_input(
        &mut self,
        execution: &Arc<super::PrivateExecutionAdmission>,
        carrier: &PreparedHostCarrier,
        payload: HostPayload<'_>,
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
    ) -> Result<PrivateHostBindingLease, ResidentError> {
        let write =
            self.mount_private_host_input(execution, carrier, payload, settlement, false)?;
        Ok(self.retain_private_host_binding(write))
    }

    fn mount_private_host_input(
        &mut self,
        execution: &Arc<super::PrivateExecutionAdmission>,
        carrier: &PreparedHostCarrier,
        payload: HostPayload<'_>,
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
        hidden: bool,
    ) -> Result<super::PendingHostValueWrite, ResidentError> {
        self.settle_dropped_custody();
        execution.ensure_open()?;
        self.prune_binding_metadata();
        if !self.state.has_lib() {
            return Err(SessionError::MissingDeclarationLibrary.into());
        }
        let scope = execution.private_scope();
        let binder = carrier.binding()?.clone();
        let id = SessionVarId::from_extract(binder.var_id);
        let facts = execution.world_execution_facts();
        let target = execution.retained_lexical_scope();
        let before = self
            .state
            .lib()
            .tips
            .get(&scope)
            .and_then(|tip| tip.inspection_world.live().cloned())
            .ok_or(SessionError::WorldCellPublicationBaseStale)?;
        // Fresh ID AND fresh name: this operation cannot retract a logical
        // head, nor retroactively classify a previously visible host binding.
        let stale_reason = if !Arc::ptr_eq(&execution.owner, self.state.admission_owner()) {
            Some("admission owner")
        } else if execution.owner_epoch != self.state.admission_owner().epoch() {
            Some("admission epoch")
        } else if execution.session() != self.state.lib().session_id() {
            Some("session")
        } else if execution.library != self.state.lib().compile_view_identity {
            Some("compile view")
        } else if execution.frozen_intent().is_some() {
            Some("final intent")
        } else if self.run_context.lexical_scope != scope {
            Some("lexical scope")
        } else if self.state.bindings().get(id).is_some() {
            Some("binding id")
        } else if self.state.resolve_in(scope, &binder.name).is_some() {
            Some("binding name")
        } else if self.hidden_host_bindings.contains_key(&id) {
            Some("hidden binding")
        } else if !Arc::ptr_eq(&before.base.source, &facts.source) {
            Some("source")
        } else if !before.base.original_source.matches(&facts.original_source) {
            Some("original source")
        } else if !before.base.target.matches(&target) {
            Some("target")
        } else if !self.state.retained_world_base_is_current(
            &before.base,
            &facts.source,
            &facts.original_source,
        )? {
            Some("inspection world")
        } else {
            None
        };
        if let Some(reason) = stale_reason {
            tracing::debug!(
                target: "tidepool::session::private_host_mount",
                %reason,
                hidden,
                binding = %binder.name,
                "private host mount base refused"
            );
            return Err(SessionError::WorldCellPublicationBaseStale.into());
        }
        execution.register_pending_host(
            id,
            if hidden {
                super::admission::PendingHostKind::Hidden
            } else {
                super::admission::PendingHostKind::Visible
            },
        )?;
        let (write, binding_capture) = match self.mount_checked_host_input_settled(
            carrier,
            payload,
            settlement,
            Some(if hidden {
                PrivateHostBinding::Hidden(execution)
            } else {
                PrivateHostBinding::Visible(execution)
            }),
        ) {
            Ok(write) => write,
            Err(error) => {
                tracing::debug!(
                    target: "tidepool::session::private_host_mount",
                    hidden,
                    binding = %binder.name,
                    %error,
                    "private host mount carrier refused"
                );
                execution.settle_pending_host(
                    id,
                    if hidden {
                        super::admission::PendingHostKind::Hidden
                    } else {
                        super::admission::PendingHostKind::Visible
                    },
                )?;
                return Err(error);
            }
        };
        let HostBindingCapture::Private(binding_commit) = binding_capture else {
            self.retire_binding_owner_settled(id);
            execution.settle_pending_host(
                id,
                if hidden {
                    super::admission::PendingHostKind::Hidden
                } else {
                    super::admission::PendingHostKind::Visible
                },
            )?;
            return Err(ResidentError::UnsupportedCheckedTurn);
        };
        let rollback = binding_commit.rollback;
        let binding_snapshot = binding_commit.snapshot;
        let result = facts
            .original_source
            .with_open_target(&target, || {
                let hidden_classification = self.hidden_host_bindings.get(&id);
                let stale_reason =
                    if hidden && hidden_classification != Some(&HiddenHostBinding::PrivateInput) {
                        Some("hidden classification")
                    } else if !hidden && hidden_classification.is_some() {
                        Some("visible classification")
                    } else if !write.matches_private_mount(&self.state, execution) {
                        Some("private mount identity")
                    } else if !self
                        .state
                        .source_lease_in(scope)
                        .is_ok_and(|live| Arc::ptr_eq(&live, &target))
                    {
                        Some("source lease")
                    } else if self
                        .state
                        .lib()
                        .tips
                        .get(&scope)
                        .and_then(|tip| tip.inspection_world.live())
                        .is_none_or(|live| !Arc::ptr_eq(live, &before))
                    {
                        Some("inspection world")
                    } else {
                        None
                    };
                if let Some(reason) = stale_reason {
                    tracing::debug!(
                        target: "tidepool::session::private_host_mount",
                        %reason,
                        hidden,
                        binding = %binder.name,
                        "private host mount transition refused"
                    );
                    return Err(SessionError::StaleStagedDeclaration);
                }
                let key = self
                    .state
                    .compile_view_key_in(scope)
                    .ok_or(SessionError::StaleStagedDeclaration)?;
                let mut base = before.base.clone();
                base.key = key;
                base.binding_snapshot = binding_snapshot;
                let after = Arc::new(super::inspection::InspectionWorldAssociation {
                    base,
                    world: before.world.clone(),
                });
                // The bind owner already classified this fresh input;
                // publish its matching runtime association in this checkout.
                self.state
                    .lib_mut()
                    .tips
                    .get_mut(&scope)
                    .expect("validated private association")
                    .inspection_world
                    .install(after.clone());
                let retained = if hidden {
                    write.retain_private_hidden_mount(&self.state, execution.clone(), before, after)
                } else {
                    write.retain_private_visible_mount(
                        &self.state,
                        execution.clone(),
                        before,
                        after,
                    )
                };
                if let Err(error) = &retained {
                    tracing::debug!(
                        target: "tidepool::session::private_host_mount",
                        hidden,
                        binding = %binder.name,
                        %error,
                        "private host mount retention refused"
                    );
                }
                retained
            })
            .map_err(SessionError::from)
            .and_then(|result| result);
        match result {
            Ok(write) => Ok(write),
            Err(error) => {
                execution.settle_pending_host(
                    id,
                    if hidden {
                        super::admission::PendingHostKind::Hidden
                    } else {
                        super::admission::PendingHostKind::Visible
                    },
                )?;
                self.retire_failed_private_host_binding(rollback)?;
                Err(error.into())
            }
        }
    }

    /// Fill the sole compiler-issued host binder without entering a placeholder.
    fn mount_checked_host_input_settled(
        &mut self,
        carrier: &PreparedHostCarrier,
        payload: HostPayload<'_>,
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
        private_input: Option<PrivateHostBinding<'_>>,
    ) -> Result<(super::PendingHostValueWrite, HostBindingCapture), ResidentError> {
        if matches!(&carrier.origin, HostCarrierOrigin::Interface { .. }) {
            return self.mount_host_interface_input(carrier, payload, settlement, private_input);
        }
        let (admission, binder) = carrier.checked_binding()?;
        if !carrier.representation.matches_payload(&payload) {
            return Err(ResidentError::UnsupportedCheckedTurn);
        }
        let scope = admission.prefix().admission().lexical_scope();
        let generation = admission.value_generation()?;
        if self.run_context.lexical_scope != scope {
            return Err(ResidentError::UnsupportedCheckedTurn);
        }
        self.validate_host_mount_geometry(scope, binder, generation)?;
        let code = carrier.code();
        let execution = code
            .certification
            .as_ref()
            .as_ref()
            .and_then(|certification| certification.checked_execution())
            .ok_or(ResidentError::UnsupportedCheckedTurn)?;
        let interface = execution
            .value_interface_certificate()
            .ok_or(ResidentError::UnsupportedCheckedTurn)?;
        let session_root = admission.snapshot().session_root().to_path_buf();
        let staged = self.state.stage_checked_value_interface(interface)?;
        self.state.validate_staged_value_interface(&staged)?;
        if self.state.mount_cancelled(self.run_context.resource_scope) {
            return Err(PreparedRuntimeError::Cancelled.into());
        }
        self.state.consume_host_carrier_reservation(
            admission,
            execution,
            &binder.name,
            carrier.representation.host_type(),
        )?;
        let execution = execution.clone();
        let representation = carrier.representation;
        let binding_capture = self.mount_host_value_with_interface_in(
            scope,
            binder,
            generation,
            carrier.code(),
            Some((
                HostBindingInstall {
                    reservation: HostBindingReservation::Carrier(admission),
                    interface: staged,
                    private_input,
                },
                &carrier.images.0,
            )),
            move |engine, realm, _| representation.build(engine, realm, payload),
            settlement,
        )?;
        match super::PendingHostValueWrite::mounted(&self.state, scope, binder, execution) {
            Ok(write) => Ok((write, binding_capture)),
            Err(error) => {
                self.retire_failed_host_capture(
                    scope,
                    SessionVarId::from_extract(binder.var_id),
                    binding_capture,
                )?;
                self.reap_evicted_stub_sources_in(&session_root);
                Err(error.into())
            }
        }
    }

    /// Mount `payload` under a freshly minted `name`/`gen` binder through a
    /// [`HostCarrier`] built once from a real compiled turn, with NO GHC
    /// compile for this mount: the binder's `var_id` is minted directly
    /// ([`tidepool_codegen::prepared_program::session_var_id`]), its
    /// `Val.G<gen>` source is a hand-written stub written at
    /// `<session_root>/Tidepool/Session/Val/G<gen>.hs` (an ordinary home
    /// module a later turn's downsweep finds on the include path -- never
    /// injected via `--inject-val`, since it has no `.hi`). The reusable
    /// carrier already retains validated representation evidence; this mount
    /// validates the fresh binding slot and payload kind.
    ///
    /// `gen`'s module is recorded as a stub generation
    /// ([`super::persistent::PersistentSession::mark_stub_generation`]) so
    /// `compile_view_in` and [`Self::inject_val_modules`] never name it as
    /// `--inject-val`.
    pub fn mount_carrier_in(
        &mut self,
        session_root: &Path,
        scope: ScopeId,
        name: &str,
        gen: Generation,
        carrier: &HostCarrier,
        payload: HostPayload<'_>,
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
    ) -> Result<BoundBinder, ResidentError> {
        let HostCarrierOrigin::Reusable(shape) = &carrier.origin else {
            return Err(ResidentError::UnsupportedCheckedTurn);
        };
        if !carrier.representation.matches_payload(&payload) {
            return Err(ResidentError::UnsupportedCheckedTurn);
        }
        self.settle_dropped_custody();
        // Reap any stub sources a prior eviction (in this or an earlier
        // call) left pending -- opportunistic, since this call already has
        // the session root a reap needs.
        self.reap_evicted_stub_sources_in(session_root);
        let module = SessionModule::val(gen).module_name();
        let binder = BoundBinder {
            name: name.to_string(),
            var_id: session_var_id(&module, name),
            module: module.clone(),
            tier: shape.tier,
            type_display: shape.type_display.clone(),
            root_head: Some(shape.root.clone()),
            host_authority: Some(carrier.representation.host_type().authority),
        };
        self.validate_host_mount_geometry(scope, &binder, gen)?;

        let _source_claim = self
            .state
            .admit_source_work_in(scope)
            .map_err(SessionError::from)?;
        let stub_source = carrier.stub_source(&module, name);
        let stub_path = session_root.join(SessionModule::val(gen).relative_hs_path());
        if let Some(parent) = stub_path.parent() {
            std::fs::create_dir_all(parent).map_err(|error| {
                ResidentError::Run(RuntimeError::Jit(EffectError::Handler(format!(
                    "host carrier stub directory {}: {error}",
                    parent.display()
                ))))
            })?;
        }
        tidepool_atomic_write::write_durable(&stub_path, stub_source.as_bytes()).map_err(
            |error| {
                ResidentError::Run(RuntimeError::Jit(EffectError::Handler(format!(
                    "host carrier stub {}: {error}",
                    error.path.display()
                ))))
            },
        )?;

        // write + mount is one transaction: a failed mount below must not
        // leave a stub source on disk with no binding to authorize it --
        // that source has never been marked a stub generation, so it would
        // sit on the include path as an ordinary, undocumented home module.
        let representation = carrier.representation;
        let mount_result = self.mount_host_value_in(
            scope,
            &binder,
            gen,
            carrier.code(),
            |engine, realm, _| representation.build(engine, realm, payload),
            settlement,
        );
        if let Err(error) = mount_result {
            std::fs::remove_file(&stub_path).ok();
            return Err(error);
        }
        self.state.mark_stub_generation(gen);
        Ok(binder)
    }

    /// Delete the on-disk `.hs` source for every stub generation
    /// [`super::persistent::PersistentSession::release_binding_roots`] has
    /// found fully unreferenced since the last reap (any eviction path: a
    /// request-carrier retire, a scope close, a declaration replacing a
    /// same-scope name, an expired observation -- see
    /// [`PersistentSession::take_retired_stub_sources`]). Best-effort: a
    /// generation with no file (already reaped, or never on this session
    /// incarnation -- see [`SessionLib::open`]'s stale-stub sweep) is not an
    /// error.
    ///
    /// [`PersistentSession::take_retired_stub_sources`]: super::persistent::PersistentSession::take_retired_stub_sources
    /// [`SessionLib::open`]: super::SessionLib::open
    pub fn reap_evicted_stub_sources_in(&mut self, session_root: &Path) {
        for gen in self.state.take_retired_stub_sources() {
            let path = session_root.join(SessionModule::val(gen).relative_hs_path());
            std::fs::remove_file(path).ok();
        }
    }

    /// Make a freshly mounted request carrier private to the source preamble
    /// that aliases it. It remains injected and rooted for closures compiled
    /// during that request, but ordinary future cells cannot name it.
    pub fn hide_host_binding_in(
        &mut self,
        scope: ScopeId,
        binder: &BoundBinder,
    ) -> Result<(), ResidentError> {
        let id = SessionVarId::from_extract(binder.var_id);
        let current = self
            .state
            .resolve_in(scope, &binder.name)
            .filter(|entry| entry.scope == scope && entry.id == id)
            .ok_or_else(|| {
                ResidentError::Run(RuntimeError::Jit(EffectError::Handler(format!(
                    "host binding `{}` is not current in its lexical scope",
                    binder.name
                ))))
            })?;
        if current.id != id {
            return Err(ResidentError::Run(RuntimeError::Jit(EffectError::Handler(
                "host binding identity changed before hiding".into(),
            ))));
        }
        self.hide_current_host_binding(scope, id);
        Ok(())
    }

    fn hide_current_host_binding(&mut self, scope: ScopeId, id: SessionVarId) {
        if let std::collections::hash_map::Entry::Vacant(entry) =
            self.hidden_host_bindings.entry(id)
        {
            entry.insert(HiddenHostBinding::Generic);
            self.state.advance_compiler_input_revision();
            self.advance_public_visibility(scope);
        }
    }

    /// Transfer a newly mounted private input into the resident cleanup owner.
    fn retain_private_host_binding(
        &self,
        write: super::PendingHostValueWrite,
    ) -> PrivateHostBindingLease {
        let execution = write
            .private_mount_owner()
            .expect("private mount issuer retains its execution owner")
            .0;
        let owner_stamp = execution.owner_stamp();
        let execution = Arc::downgrade(execution);
        PrivateHostBindingLease {
            retained: Some(AbandonedPrivateHostBinding { write }),
            cleanup: CustodyLease::new(self.custody_cleanup.clone()),
            owner_stamp,
            execution,
        }
    }

    /// Commit cleanup while borrowing the original owner through refusal.
    pub fn retire_private_host_binding_lease(
        &mut self,
        lease: &mut PrivateHostBindingLease,
    ) -> Result<(), ResidentError> {
        if !Arc::ptr_eq(&lease.cleanup.0, &self.custody_cleanup) {
            return Err(ResidentError::ForeignCustody);
        }
        if let Some(retained) = lease.retained.as_ref() {
            let (execution, binder) = retained
                .write
                .private_mount_owner()
                .ok_or(SessionError::StaleStagedDeclaration)?;
            self.retire_private_host_binding_owner(execution, binder, &retained.write)?;
            lease.retained.take();
        }
        Ok(())
    }

    /// Retire the exact never-visible input issued to this execution. Its
    /// original write stays borrowed until publication and the final lease drop.
    pub fn retire_private_host_binding_owner(
        &mut self,
        execution: &super::PrivateExecutionAdmission,
        binder: &BoundBinder,
        write: &super::PendingHostValueWrite,
    ) -> Result<(), ResidentError> {
        self.settle_dropped_custody();
        execution.admit_pending_host_retirement()?;
        self.prune_binding_metadata();
        if !self.state.has_lib() {
            return Err(SessionError::MissingDeclarationLibrary.into());
        }
        let target = execution.retained_lexical_scope();
        let facts = execution.world_execution_facts();
        let id = SessionVarId::from_extract(binder.var_id);
        let hidden = write.matches_private_hidden_mount(&self.state, execution, id);
        let visible = write.matches_private_visible_mount(&self.state, execution, id);
        let kind = match (hidden, visible) {
            (true, false) => super::admission::PendingHostKind::Hidden,
            (false, true) => super::admission::PendingHostKind::Visible,
            _ => return Err(SessionError::StaleStagedDeclaration.into()),
        };
        execution.commit_pending_retirement(id, kind, || {
            super::RuntimeOriginalSource::with_sources_and_targets(
                [facts.original_source.clone()],
                [target.clone()],
                |_, _| {
                    Ok((|| {
                        let scope = execution.private_scope();
                        if (hidden
                            && self.hidden_host_bindings.get(&id)
                                != Some(&HiddenHostBinding::PrivateInput))
                            || (visible
                                && (execution.completed_values.lock().contains_key(&id)
                                    || self.hidden_host_bindings.contains_key(&id)))
                            || self.state.bindings().get(id).is_none_or(|entry| {
                                entry.scope != scope
                                    || entry.name.0 != binder.name
                                    || self.state.is_stub_module(entry.module)
                            })
                        {
                            return Err(SessionError::StaleStagedDeclaration);
                        }
                        let association = self
                            .state
                            .lib()
                            .tips
                            .get(&scope)
                            .and_then(|tip| tip.inspection_world.live().cloned())
                            .ok_or(SessionError::WorldCellPublicationBaseStale)?;
                        if !association
                            .base
                            .original_source
                            .matches(&facts.original_source)
                            || !association.base.target.matches(&target)
                            || !Arc::ptr_eq(&association.base.source, &facts.source)
                            || !self.state.retained_world_base_is_current(
                                &association.base,
                                &facts.source,
                                &facts.original_source,
                            )?
                        {
                            return Err(SessionError::WorldCellPublicationBaseStale);
                        }
                        let binding_snapshot = self
                            .state
                            .retire_binding_owner_with_scope_snapshot(scope, id)?;
                        self.finish_retired_binding_metadata(id);
                        let after = self
                            .state
                            .compile_view_key_in(scope)
                            .expect("validated private association remains live");
                        let updated = Arc::new(super::inspection::InspectionWorldAssociation {
                            base: super::inspection::InspectionWorldBase {
                                key: after,
                                binding_snapshot,
                                ..association.base.clone()
                            },
                            world: association.world.clone(),
                        });
                        self.state
                            .lib_mut()
                            .tips
                            .get_mut(&scope)
                            .expect("validated private association")
                            .inspection_world
                            .install(updated);
                        Ok(())
                    })())
                },
            )
            .map_err(SessionError::from)?
        })?;
        Ok(())
    }

    /// Withdraw a private request carrier from future source views while any
    /// prepared work that already leased it retains its exact generation.
    ///
    /// `session_root` is used only to reap a stub generation's `.hs` source
    /// if this retirement is what drops it to zero live references (see
    /// [`Self::reap_evicted_stub_sources_in`]); an ordinary compiler-issued
    /// binding has no stub source and this is then a no-op past the retire
    /// itself.
    pub fn retire_host_binding_owner(&mut self, session_root: &Path, binder: &BoundBinder) {
        let id = SessionVarId::from_extract(binder.var_id);
        self.retire_binding_owner(id);
        self.reap_evicted_stub_sources_in(session_root);
    }

    /// Retire an exact binding owner while preserving existing dependency leases.
    pub fn retire_binding_owner(&mut self, id: SessionVarId) {
        self.settle_dropped_custody();
        self.retire_binding_owner_settled(id);
    }

    fn retire_binding_owner_settled(&mut self, id: SessionVarId) {
        let scope = self.state.bindings().get(id).map(|entry| entry.scope);
        self.state.retire_binding_owner(id);
        self.finish_binding_owner_retirement(id, scope);
    }

    fn finish_binding_owner_retirement(&mut self, id: SessionVarId, scope: Option<ScopeId>) {
        if let Some(scope) = scope {
            self.advance_public_visibility(scope);
        }
        self.finish_retired_binding_metadata(id);
    }

    fn retire_failed_host_capture(
        &mut self,
        scope: ScopeId,
        binding: SessionVarId,
        capture: HostBindingCapture,
    ) -> Result<(), ResidentError> {
        match capture {
            HostBindingCapture::Ordinary => {
                self.retire_binding_owner_settled(binding);
                Ok(())
            }
            HostBindingCapture::Private(commit) => {
                if commit.rollback.scope != scope || commit.rollback.binding != binding {
                    return Err(ResidentError::ForeignCustody);
                }
                self.retire_failed_private_host_binding(commit.rollback)
            }
        }
    }

    fn retire_failed_private_host_binding(
        &mut self,
        rollback: super::persistent::PrivateHostBindingRollback,
    ) -> Result<(), ResidentError> {
        let super::persistent::PrivateHostBindingRollback {
            stamp,
            scope,
            binding,
            epoch,
        } = rollback;
        if !stamp.matches(self.state.admission_owner())
            || self
                .state
                .bindings()
                .get(binding)
                .is_none_or(|entry| entry.scope != scope)
            || self.state.prepare_public_visibility_advance(scope)? != epoch
        {
            return Err(ResidentError::ForeignCustody);
        }
        self.state.retire_binding_owner(binding);
        self.state.commit_public_visibility_advance(scope, epoch);
        self.finish_retired_binding_metadata(binding);
        Ok(())
    }

    fn finish_retired_binding_metadata(&mut self, id: SessionVarId) {
        if self.hidden_host_bindings.get(&id) == Some(&HiddenHostBinding::Generic) {
            self.hidden_host_bindings.remove(&id);
            self.state.advance_compiler_input_revision();
        }
        self.prune_binding_metadata();
    }

    fn validate_host_mount_geometry(
        &self,
        scope: ScopeId,
        binder: &BoundBinder,
        generation: Generation,
    ) -> Result<(), ResidentError> {
        if !self.state.scope_tree().is_live(scope) {
            return Err(SessionError::DeadScope(scope).into());
        }
        self.state
            .validate_new_binding_ids([SessionVarId::from_extract(binder.var_id)])?;
        self.state
            .validate_fresh_host_binding_in(scope, &binder.name)?;
        if binder.module != SessionModule::val(generation).module_name() {
            return Err(host_mount_failure(
                "host binder differs from its mount generation",
            ));
        }
        Ok(())
    }

    fn validate_compiled_mount_target(
        &self,
        scope: ScopeId,
        binder: &BoundBinder,
        gen: Generation,
        code: &TurnCode<'_>,
        expected: HostBindingType,
    ) -> Result<HostRepresentation, ResidentError> {
        self.validate_host_mount_geometry(scope, binder, gen)?;
        let (_, representation) = host_representation(binder, code, expected)?;
        Ok(representation)
    }

    /// Install, build, bind, and unpin one payload-independent interface as
    /// one transaction. A carrier program is needed to bootstrap a fresh
    /// machine, but it owns no live value after the handle is adopted by the
    /// binding table, so its install pin must never escape this method.
    fn mount_host_value_in(
        &mut self,
        scope: ScopeId,
        binder: &BoundBinder,
        gen: Generation,
        code: TurnCode<'_>,
        build: impl FnOnce(
            &mut super::prepared::PreparedEngine,
            RealmId,
            &DataConTable,
        ) -> Result<PreparedHandle, PreparedRuntimeError>,
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
    ) -> Result<(), ResidentError> {
        refuse_checked_turn(&code)?;
        self.mount_host_value_with_interface_in(scope, binder, gen, code, None, build, settlement)?
            .require_ordinary()
    }

    fn mount_host_value_with_interface_in(
        &mut self,
        scope: ScopeId,
        binder: &BoundBinder,
        gen: Generation,
        code: TurnCode<'_>,
        prepared: Option<(HostBindingInstall<'_>, &NativeImageBundle)>,
        build: impl FnOnce(
            &mut super::prepared::PreparedEngine,
            RealmId,
            &DataConTable,
        ) -> Result<PreparedHandle, PreparedRuntimeError>,
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
    ) -> Result<HostBindingCapture, ResidentError> {
        let (install, images) = prepared.unzip();
        if matches!(
            &install,
            Some(HostBindingInstall {
                private_input: Some(_),
                ..
            })
        ) {
            self.state.ensure_public_visibility_capacity(scope, 2)?;
        }
        let _source_claim = self
            .state
            .admit_source_work_in(scope)
            .map_err(SessionError::from)?;
        self.state
            .validate_new_binding_ids([SessionVarId::from_extract(binder.var_id)])?;
        let table = code
            .table()
            .with_json_layout(json_runtime_layout_optional(code.prepared()));
        let admission = self.admit_turn_code_with_images_in(
            scope,
            code,
            TurnInstallationAdmission::Compilation,
            images,
        )?;
        let provenance = self.provenance_for(&admission)?;
        let installed = self.install_admitted_turn(
            admission,
            match images {
                Some(bundle) => TurnImageAcquisition::Ready { bundle },
                None => TurnImageAcquisition::Compile,
            },
            provenance,
            None,
        )?;
        let program = installed.program;
        let source_keys = installed.source_keys;
        let realm = self.run_context.resource_scope;
        let mounted = (|| {
            let handle = {
                let engine = self.state.require_prepared()?;
                build(engine, realm, &table)?
            };
            self.mount_host_handle_prepared(
                program, scope, binder, gen, handle, install, settlement,
            )
        })();
        if let Some(engine) = self.state.prepared_mut() {
            engine.unpin(program);
        }
        if mounted.is_err() {
            self.retire_failed_turn_source_instances(scope, &source_keys);
        }
        mounted
    }

    /// Install a just-built host handle. Unlike externally supplied custody,
    /// this method owns the handle outright, so each failure releases it in
    /// this same checkout instead of relying on deferred custody cleanup. The
    /// pinned carrier supplies the entry unit; host-built values can be ownerless.
    fn mount_host_handle_prepared(
        &mut self,
        program: ProgramId,
        scope: ScopeId,
        binder: &BoundBinder,
        gen: Generation,
        handle: PreparedHandle,
        install: Option<HostBindingInstall<'_>>,
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
    ) -> Result<HostBindingCapture, ResidentError> {
        self.bind_prepared(
            scope,
            gen,
            &[(binder, handle)],
            match install {
                Some(install) => PreparedBindingInstall::Host(install),
                None => PreparedBindingInstall::Turn(program),
            },
            &Arc::new(ProgramProvenance::default()),
            settlement,
        )?
        .into_host()
    }

    /// Transfer an admitted activation input to its compiler-typed binding.
    fn mount_activation_binding_prepared(
        &mut self,
        scope: ScopeId,
        binder: &BoundBinder,
        gen: Generation,
        reservation: &super::RuntimeBindingInterfaceReservation,
        custody: RootCustody,
        staged_interface: super::persistent::StagedCheckedValueInterface,
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
        private_input: Option<PrivateHostBinding<'_>>,
    ) -> Result<HostBindingCapture, ResidentError> {
        custody.checked_handle(&self.custody_cleanup)?;
        let transfer = custody.into_transfer();
        let provenance = Arc::clone(&transfer.provenance);
        let raw = transfer.handle;
        let engine = self.state.require_prepared()?;
        let Some(handle) = engine.prepared_handle_of(raw) else {
            return Err(PreparedRuntimeError::Run(
                tidepool_codegen::prepared_program::ExecutionError::UnknownPreparedHandle,
            )
            .into());
        };
        // `bind_prepared` owns the handle from here, releasing it on failure.
        transfer.commit();
        self.bind_prepared(
            scope,
            gen,
            &[(binder, handle)],
            PreparedBindingInstall::Host(HostBindingInstall {
                reservation: HostBindingReservation::Interface(reservation),
                interface: staged_interface,
                private_input,
            }),
            &provenance,
            settlement,
        )?
        .into_host()
    }

    /// Borrow a retained value as the final field of a typed constructor.
    /// The caller keeps the handle alive through resumption; the resulting heap
    /// value has ordinary Haskell reachability independent of that root.
    pub fn resume_framed_custody(
        &mut self,
        hole: ResidentHole,
        custody: &RootCustody,
        constructor: tidepool_repr::DataConId,
        prefix: Vec<HaskellValue>,
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
    ) -> Result<ResidentOutcome, ResidentError> {
        self.resume_framed_custody_classified(hole, custody, constructor, prefix, settlement)
            .map_err(ResidentResumeError::into_inner)
    }

    /// [`Self::resume_framed_custody`] retaining whether the parked frame
    /// consumed the framed handle before a failure.
    pub fn resume_framed_custody_classified(
        &mut self,
        hole: ResidentHole,
        custody: &RootCustody,
        constructor: tidepool_repr::DataConId,
        prefix: Vec<HaskellValue>,
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
    ) -> Result<ResidentOutcome, ResidentResumeError> {
        let handle = custody
            .checked_handle(&self.custody_cleanup)
            .map_err(ResidentResumeError::Rejected)?;
        let cont_id = match hole {
            ResidentHole::Plain(hole) => hole.id,
            ResidentHole::Binding(hole) => hole.id,
            ResidentHole::ProjectedBinding(hole) => hole.id,
        };
        self.reenter(
            &cont_id,
            ResidentResumeInput::FramedHandle {
                handle,
                constructor,
                prefix,
            },
            Some(&custody.provenance),
            settlement,
        )
    }

    /// Structurally build each owned prefix field directly into the framed
    /// answer, then append the borrowed custody field. This keeps the prefix
    /// out of a collected `HaskellValue` tree while preserving the existing
    /// frame-consumption classification and borrowed-root lifetime.
    pub fn resume_framed_custody_sources_classified<T>(
        &mut self,
        hole: ResidentHole,
        custody: &RootCustody,
        constructor: tidepool_repr::DataConId,
        prefix: Vec<T>,
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
    ) -> Result<ResidentOutcome, ResidentResumeError>
    where
        T: tidepool_bridge::ToHaskell + Send + 'static,
    {
        let handle = custody
            .checked_handle(&self.custody_cleanup)
            .map_err(ResidentResumeError::Rejected)?;
        let cont_id = match hole {
            ResidentHole::Plain(hole) => hole.id,
            ResidentHole::Binding(hole) => hole.id,
            ResidentHole::ProjectedBinding(hole) => hole.id,
        };
        self.reenter(
            &cont_id,
            ResidentResumeInput::FramedHandleSources {
                handle,
                constructor,
                prefix: prefix
                    .into_iter()
                    .map(|field| Box::new(field) as Box<dyn tidepool_bridge::ToHaskell + Send>)
                    .collect(),
            },
            Some(&custody.provenance),
            settlement,
        )
    }

    /// Borrow the result under single-field constructors, inner to outer.
    /// Every wrapper is checked against the parked reply's compiler graph.
    pub fn resume_nested_custody_classified(
        &mut self,
        hole: ResidentHole,
        custody: &RootCustody,
        constructors: Vec<DataConId>,
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
    ) -> Result<ResidentOutcome, ResidentResumeError> {
        let handle = custody
            .checked_handle(&self.custody_cleanup)
            .map_err(ResidentResumeError::Rejected)?;
        let cont_id = hole.cont_id().to_owned();
        self.reenter(
            &cont_id,
            ResidentResumeInput::NestedHandle {
                handle,
                constructors,
            },
            Some(&custody.provenance),
            settlement,
        )
    }

    /// Whether the resident machine has been bootstrapped yet. `false` from
    /// [`Self::unbootstrapped`] until the session's first real turn brings the
    /// machine up (`run_with_sites`/`run_bind_with_sites`/`run_child`/
    /// `run_child_pure`).
    pub fn is_bootstrapped(&self) -> bool {
        self.state.is_bootstrapped()
    }

    /// Typed machine-integrity observation for the host reentry boundary.
    /// Registry ownership remains outside this value, so callers must still
    /// acquire an ordinary checkout before executing anything.
    #[must_use]
    pub fn machine_disposition(&self) -> Option<tidepool_codegen::machine::MachineDisposition> {
        self.state.machine_disposition()
    }

    #[must_use]
    pub fn data_con_table(&self) -> &DataConTable {
        self.state.session_table()
    }

    /// Number of live [`ValueHandle`]s outstanding on this session's machine
    /// (0 before the machine is bootstrapped) — the mount seam's ownership-
    /// accounting read: a handle minted over a finalize payload
    /// ([`Self::live_payload_handle`]) counts here until binding installation,
    /// owned custody release, or resource-scope close releases it.
    pub fn value_handle_count(&mut self) -> usize {
        self.settle_dropped_custody();
        self.state.value_handle_count()
    }

    /// Whether the resident compiler has an incomplete, unusable module.
    pub fn compilation_failed(&self) -> bool {
        self.state.machine_disposition().is_some_and(|disposition| {
            disposition == tidepool_codegen::machine_state::MachineDisposition::Unavailable
        })
    }

    /// Unavailable before bootstrap and while a turn owns the machine.
    pub fn heap_stats(&self) -> Option<tidepool_codegen::machine::HeapStats> {
        self.state.heap_stats()
    }

    /// The CURRENT persistent binding names (newest gen per name) — what a
    /// machine rotation would lose (enumerated, legible loss, never silent).
    pub fn binding_names(&self) -> Vec<String> {
        self.state
            .bindings()
            .iter_current()
            .map(|(name, _)| name.0.clone())
            .collect()
    }

    // -- scopes --------------------------------------------------------------

    /// Mint a fresh child scope of `parent` ([`ScopeId::ROOT`] for a top-level
    /// invocation scope). `None` if `parent` is not live.
    pub fn mint_scope(&mut self, parent: ScopeId) -> Option<ScopeId> {
        self.state.mint_scope(parent)
    }

    /// Freeze an actor's lexical environment into an independent retained root.
    pub fn capture_checkpoint_scope(
        &mut self,
        parent: ScopeId,
    ) -> Result<super::CapturedCheckpointScope, SessionError> {
        self.settle_dropped_custody();
        self.state.capture_checkpoint_scope(parent)
    }

    pub fn mint_detached_scope(&mut self, parent: ScopeId) -> Option<ScopeId> {
        self.state.mint_detached_scope(parent)
    }

    pub fn retain_scope_dependencies(&mut self, source: ScopeId, target: ScopeId) -> bool {
        self.state.retain_scope_dependencies(source, target)
    }

    /// Immutable value-binding snapshot captured when `scope` was minted.
    #[must_use]
    pub fn binding_tip_id(
        &self,
        scope: ScopeId,
    ) -> Option<tidepool_codegen::binding_table::BindingTipId> {
        self.state.binding_tip_id(scope)
    }

    /// Mint a fresh actor lexical root with no ambient declaration or value
    /// ancestry. Program visibility must be supplied through exact imports.
    pub fn mint_isolated_scope(&mut self) -> ScopeId {
        self.state.mint_isolated_scope()
    }
    pub fn mint_isolated_scope_with_lease(
        &mut self,
    ) -> Result<Arc<super::RuntimeLexicalScopeLease>, SessionError> {
        self.settle_dropped_custody();
        self.state.mint_isolated_scope_with_lease()
    }
    pub fn mint_notebook_scope_with_lease(
        &mut self,
        prerequisite: Option<Arc<super::RuntimeLexicalScopeLease>>,
    ) -> Result<Arc<super::RuntimeLexicalScopeLease>, SessionError> {
        self.settle_dropped_custody();
        self.state.mint_notebook_scope_with_lease(prerequisite)
    }
    /// Mint the provisional notebook only outside compiler-source sequencing.
    /// Permission to initiate replacement is held by the actor owner separately.
    pub fn mint_unpublished_notebook_scope(
        &mut self,
        prerequisite: Option<Arc<super::RuntimeLexicalScopeLease>>,
    ) -> Result<super::UnpublishedNotebookScope, SessionError> {
        self.settle_dropped_custody();
        self.state.mint_unpublished_notebook_scope(prerequisite)
    }

    pub fn adopt_initial_notebook_scope(
        &mut self,
        scope: ScopeId,
    ) -> Result<Arc<super::RuntimeLexicalScopeLease>, SessionError> {
        self.settle_dropped_custody();
        self.state.adopt_initial_notebook_scope(scope)
    }
    pub fn adopt_initial_notebook_scope_with_source(
        &mut self,
        scope: ScopeId,
        prerequisite: Option<Arc<super::RuntimeLexicalScopeLease>>,
    ) -> Result<Arc<super::RuntimeLexicalScopeLease>, SessionError> {
        self.settle_dropped_custody();
        self.state
            .adopt_initial_notebook_scope_with_source(scope, prerequisite)
    }

    pub fn adopt_initial_notebook_facades(
        &mut self,
        scope: ScopeId,
        projections: Vec<Arc<super::CertifiedDeclarationProjection>>,
    ) -> Result<(), SessionError> {
        self.state
            .adopt_initial_notebook_facades(scope, projections)
    }

    /// The persistent binding names visible at `scope`: its own mutable frame over
    /// the immutable inherited tip captured when the scope was minted.
    /// `binding_names_in(ScopeId::ROOT)` is [`Self::binding_names`]'s set.
    pub fn binding_names_in(&self, scope: ScopeId) -> Vec<String> {
        self.state
            .bindings()
            .iter_current_in(self.state.scope_tree(), scope)
            .into_iter()
            .filter(|(_, entry)| !self.hidden_host_bindings.contains_key(&entry.id))
            .map(|(name, _)| name.0.clone())
            .collect()
    }

    /// Term-level names visible to a GHCi-style `:bindings` query.
    ///
    /// The declaration environment and materialized binding store are one
    /// lexical view. Materialized names win on collision, matching ordinary
    /// turn compilation, and the returned order is deterministic. This query
    /// never forces a live value.
    pub fn workbench_bindings_in(&self, scope: ScopeId) -> Vec<super::WorkbenchBinding> {
        let mut bindings = std::collections::BTreeMap::new();
        for (item, generation) in self.state.lib().current_declarations_in(scope) {
            if let super::ExportItem::Value { name } = &item {
                let binding = match self.state.lib().declaration_value_type(generation, name) {
                    Some(ty) => {
                        super::WorkbenchBinding::typed_declaration(name.clone(), ty.to_owned())
                    }
                    None => super::WorkbenchBinding::declaration(name.clone(), item.render_entry()),
                };
                bindings.insert(name.clone(), binding.with_generation(Some(generation)));
            }
        }
        for name in self.binding_names_in(scope) {
            let (generation, type_display) = self
                .current_binding_in(scope, &name)
                .map(|(_, module, _, type_display)| (Some(module.gen().0), type_display))
                .unwrap_or_default();
            bindings.insert(
                name.clone(),
                super::WorkbenchBinding::materialized(name, type_display)
                    .with_generation(generation),
            );
        }
        bindings.into_values().collect()
    }

    /// Retain one compatibility inspection batch against the exact declaration
    /// generations it observed. Stale entries are ignored by the declaration
    /// log owner.
    pub fn retain_declaration_value_types_in(
        &mut self,
        scope: ScopeId,
        types: &[(String, u64, String)],
    ) {
        self.state
            .lib_mut()
            .retain_declaration_value_types_in(scope, types);
    }

    /// Check exact current declaration source without evaluating a live value.
    /// Materialized bindings shadow declarations in the resident lexical view.
    pub fn workbench_declaration_matches_in(
        &self,
        scope: ScopeId,
        name: &str,
        source: &str,
        required_imports: &super::SourceImports,
    ) -> bool {
        if self.current_binding_in(scope, name).is_some() {
            return false;
        }
        let library = self.state.lib();
        library
            .current_declarations_in(scope)
            .into_iter()
            .any(|(item, generation)| {
                matches!(item, super::ExportItem::Value { name: ref declared } if declared == name)
                    && library
                        .log
                        .turn(tidepool_repr::Generation(generation))
                        .is_some_and(|turn| {
                            let mut imports = turn.external_imports.clone();
                            imports.extend(&turn.normalized.prologue.workbench_imports());
                            required_imports
                                .specs()
                                .iter()
                                .all(|required| imports.specs().contains(required))
                                && turn.normalized.body.trim() == source.trim()
                        })
            })
    }

    /// Exact restored declaration tips and unavailable prior-machine bindings.
    #[must_use]
    pub fn declaration_recovery_report(&self) -> Option<super::DeclarationRecoveryReport> {
        self.state.lib().declaration_recovery_report()
    }

    /// How many names `scope`'s OWN frame binds (accounting class 3, per
    /// scope — inherited names are not counted, only locally-bound ones).
    /// Returns to 0 when the scope retires.
    pub fn scope_binding_count(&self, scope: ScopeId) -> usize {
        self.state.scope_binding_count(scope)
    }

    /// Number of persistent GC roots registered on this session's machine
    /// (accounting class 4 — the GC ROOT LEDGER; 0 before the machine
    /// bootstraps). This is the WITNESS for [`Self::retire_scope`]: it drops
    /// by exactly the receipt's `roots_released` and by nothing else.
    ///
    /// Deliberately separate from classes 1 (`stowed_roots_count() ==
    /// parked_count()`) and 2 ([`Self::value_handle_count`]), which a scope
    /// retirement leaves untouched — folding them together is what makes a
    /// leak invisible.
    pub fn persistent_roots_count(&mut self) -> usize {
        self.settle_dropped_custody();
        self.state.persistent_roots_count()
    }

    /// Accounting class 1 — the PARKED-CONTINUATION roots, as the pair that
    /// must always agree (`stowed_roots_count() == parked_count()`, the
    /// machine's own quiescence invariant). 0 before the machine bootstraps.
    /// A scope retirement must leave both UNCHANGED: a parked frame's root is
    /// a realm's, not a scope's, and folding the two classes together is how a
    /// leak becomes invisible.
    pub fn stowed_roots_count(&self) -> usize {
        self.state.stowed_roots_count()
    }

    /// The parked-frame half of accounting class 1 — see
    /// [`Self::stowed_roots_count`].
    pub fn parked_count(&self) -> usize {
        self.state.parked_count()
    }

    /// Complete cleanup after the exact source retirement; never publish the
    /// private overlay into either notebook generation.
    pub fn settle_superseded_private_execution(
        &mut self,
        execution: &super::PrivateExecutionAdmission,
        proof: &super::RuntimeSourceRetirementProof,
    ) -> Result<super::SupersededPrivateExecution, SessionError> {
        let settled = self
            .state
            .settle_superseded_private_execution(execution, proof)?;
        self.prune_binding_metadata();
        self.advance_public_visibility(execution.private_scope());
        Ok(settled)
    }

    /// Retire `scope` and its subtree: drop their binding-store frames and
    /// release the GC roots those bindings solely owned. See
    /// [`PersistentSession::retire_scope`] for the sole-ownership rule and the
    /// deregistered-is-not-reclaimed bound; retiring ROOT or an already-retired
    /// scope is a no-op returning an all-zero receipt.
    pub fn retire_scope(&mut self, scope: ScopeId) -> ScopeRetirement {
        let retirement = self.state.retire_scope(scope);
        self.prune_binding_metadata();
        self.advance_public_visibility(scope);
        retirement
    }

    fn validate_activation_preview_code(
        admission: &RuntimeActivationPreviewAdmission,
        code: &TurnCode<'_>,
    ) -> Result<(), ResidentError> {
        let proof = code
            .certification()
            .and_then(|certification| certification.checked_activation_preview())
            .ok_or(ResidentError::ActivationPreviewRefused {
                binding: admission.binding(),
            })?;
        if !proof.matches_input(admission.input_interface())
            || proof.original_context_digest() != admission.original_context_digest()
            || !admission.matches_original_display(proof)
        {
            return Err(ResidentError::ActivationPreviewRefused {
                binding: admission.binding(),
            });
        }
        Ok(())
    }

    #[cfg(test)]
    fn admit_turn_code_in<'a>(
        &mut self,
        scope: ScopeId,
        code: TurnCode<'a>,
        authority: TurnInstallationAdmission<'_>,
    ) -> Result<AdmittedTurnCode<'a>, ResidentError> {
        self.admit_turn_code_with_images_in(scope, code, authority, None)
    }

    fn admit_turn_code_with_images_in<'a>(
        &mut self,
        scope: ScopeId,
        code: TurnCode<'a>,
        authority: TurnInstallationAdmission<'_>,
        images: Option<&NativeImageBundle>,
    ) -> Result<AdmittedTurnCode<'a>, ResidentError> {
        match &authority {
            TurnInstallationAdmission::Compilation => {
                refuse_generic_activation_preview_install(code.certification())?;
            }
            TurnInstallationAdmission::ActivationPreviewFresh(admission) => {
                if admission.is_consumed() {
                    return Err(ResidentError::ActivationPreviewRefused {
                        binding: admission.binding(),
                    });
                }
                Self::validate_activation_preview_code(admission, &code)?;
            }
            TurnInstallationAdmission::ActivationPreviewSpent(spent) => {
                Self::validate_activation_preview_code(spent.admission(), &code)?;
            }
        }
        self.state
            .admit_source_work_in(scope)
            .map_err(SessionError::SourceAdmission)?;
        let preview = match &authority {
            TurnInstallationAdmission::Compilation => None,
            TurnInstallationAdmission::ActivationPreviewFresh(admission) => Some(*admission),
            TurnInstallationAdmission::ActivationPreviewSpent(spent) => Some(spent.admission()),
        };
        if let Some(admission) = preview {
            self.state
                .source_transaction
                .as_ref()
                .ok_or(super::SourceAdmissionError::MissingTransaction)
                .and_then(|source| {
                    source.admit_original(
                        &admission.original_source(),
                        Some(admission.source_lease()),
                    )
                })
                .map_err(SessionError::SourceAdmission)?;
        }
        let resolved = if let Some(certification) = code.certification() {
            let plan = match images {
                Some(images) => images.native_plan(&code)?.clone(),
                None => {
                    match certification.purpose() {
                        TurnPurpose::Execution { .. } => {}
                        TurnPurpose::Ordinary { original } => {
                            if !original.as_ref().is_some_and(|original| {
                                original.matches_bundle(
                                    code.prepared(),
                                    &certification.groups,
                                    &certification.target_owners,
                                    &certification.package_interfaces,
                                    code.table(),
                                    code.sites(),
                                )
                            }) {
                                return Err(PreparedRuntimeError::certified_target_owners().into());
                            }
                        }
                        TurnPurpose::ActivationPreview(_) | TurnPurpose::HostPrototype(_) => {
                            return Err(PreparedRuntimeError::MissingPreparedNativeImage.into());
                        }
                    }
                    NativeImagePlan::new(
                        super::prepared::NativeInstantiationPlan::prepare_for_engine(
                            &code,
                            &self.state.certified_image_registry(),
                            self.state.prepared(),
                        )?,
                    )?
                }
            };
            match plan {
                NativeImagePlan::Checked(plan) => NativeTurnAdmission::Native(
                    self.state.resolve_native_turn_in(scope, &code, plan)?,
                ),
                NativeImagePlan::Closed(plan) => NativeTurnAdmission::Closed {
                    plan,
                    origin: self.captured_source_origin()?,
                },
            }
        } else {
            if images.is_some() {
                return Err(PreparedRuntimeError::MissingPreparedNativeImage.into());
            }
            NativeTurnAdmission::Portable
        };
        Ok(AdmittedTurnCode {
            code,
            scope,
            resolved,
        })
    }

    fn provenance_for(
        &self,
        admission: &AdmittedTurnCode<'_>,
    ) -> Result<PreparedProgramProvenance, ResidentError> {
        let code = &admission.code;
        if code.provenance.get().is_none() {
            let plan = CompiledProvenancePlan::build(code)?;
            // Concurrent readers can compute the same immutable plan; only
            // the retained winner is observed, and failures are not memoized.
            let _ = code.provenance.set(plan);
        }
        let mut provenance = code
            .provenance
            .get()
            .expect("plan was initialized")
            .instantiate(&self.display_owners);
        let mut retained = Vec::new();
        if let NativeTurnAdmission::Native(resolved) = &admission.resolved {
            retained = resolved.retained_provenance().collect();
        }
        {
            let provenance = Arc::make_mut(&mut provenance);
            if let Some(super::turn::TurnPurpose::Execution { prefix, execution }) = code
                .certification()
                .map(|certification| certification.purpose())
            {
                provenance.source_originals = prefix
                    .historical_native_sources()
                    .selected_publications(execution.selected_source_originals());
            }
            for original in retained {
                provenance.merge_metadata(original)?;
            }
            provenance.original_sources = NativeSourceCustody::default();
        }
        Ok(PreparedProgramProvenance {
            code_owner: code.provenance.clone(),
            metadata: provenance,
        })
    }

    fn next_cont_id(&self) -> String {
        self.cont_id_issuer.next_id()
    }

    /// Run one prepared turn. A suspended session rejects this because nested
    /// runs are owned by the child-run path.
    ///
    /// `table` is this turn's constructor metadata; it is merged into the
    /// session table (later turns are a subset, so the merge is monotone).
    pub fn run_with_sites(
        &mut self,
        name_hint: &str,
        code: TurnCode<'_>,
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
    ) -> Result<ResidentOutcome, ResidentError> {
        self.run_transient_with_sites(name_hint, code, settlement)
    }

    /// Run the effects and pattern match of a checked item with no captures.
    /// The disposition follows the continuation through every suspension.
    pub fn run_discarding_result(
        &mut self,
        code: TurnCode<'_>,
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
    ) -> Result<ResidentOutcome, ResidentError> {
        self.run_prepared(
            code,
            PreparedTurnMode::Value(ResultObservation::Discard),
            settlement,
        )
    }

    fn validate_mounted_activation_input(
        &self,
        mounted: &MountedActivationInput,
    ) -> Result<(), ResidentError> {
        if self.run_context != mounted.run_context
            || self
                .state
                .public_visibility_snapshot_in(mounted.scope)
                .as_ref()
                != Some(&mounted.visibility)
            || self
                .state
                .bindings()
                .get(mounted.binding)
                .is_none_or(|entry| {
                    entry.scope != mounted.scope
                        || entry.value.handle != mounted.handle
                        || entry.module != mounted.interface.value_interface_certificate().owner()
                })
            || self
                .state
                .retained_checked_value_artifact(
                    mounted.interface.value_interface_certificate().owner(),
                )
                .is_none_or(|artifact| {
                    !Arc::ptr_eq(artifact, &mounted.interface.value_interface_certificate())
                })
        {
            return Err(ResidentError::ActivationPreviewRefused {
                binding: mounted.binding,
            });
        }
        Ok(())
    }

    /// Capture the exact postmount view while preserving the original code owner.
    pub fn admit_activation_preview(
        &mut self,
        mounted: MountedActivationInput,
        view: super::SessionCompileView,
    ) -> Result<Arc<RuntimeActivationPreviewAdmission>, ResidentError> {
        self.settle_dropped_custody();
        self.validate_mounted_activation_input(&mounted)?;
        let current = self
            .state
            .compile_view_in(mounted.scope)
            .ok_or(SessionError::DeadScope(mounted.scope))?;
        if view.session() != current.session()
            || view.lexical_scope() != mounted.scope
            || view.session_root() != current.session_root()
            || view.reachable_values() != current.reachable_values()
        {
            return Err(ResidentError::ActivationPreviewRefused {
                binding: mounted.binding,
            });
        }
        let view_digest = self
            .state
            .compile_view_digest_in(mounted.scope)
            .ok_or(SessionError::DeadScope(mounted.scope))?;
        let (generation, _) = self.state.reserve_value_generations(1)?;
        let owner_epoch = self.state.admission_owner().epoch();
        let mut hash = blake3::Hasher::new();
        hash.update(b"TidepoolActivationPreview2");
        hash.update(&owner_epoch.to_le_bytes());
        hash.update(&view_digest);
        hash.update(&generation.0.to_le_bytes());
        hash.update(&mounted.binding.raw().to_le_bytes());
        hash.update(&mounted.interface.admission_digest());
        hash.update(&mounted.original_execution.identity());
        hash.update(&mounted.run_context.principal.identity.to_le_bytes());
        hash.update(&mounted.run_context.principal.incarnation.to_le_bytes());
        hash.update(&mounted.run_context.resource_scope.0.to_le_bytes());
        let scope_lease = self.state.retain_lexical_scope(mounted.scope)?;
        Ok(Arc::new(RuntimeActivationPreviewAdmission {
            owner: self.state.admission_owner().clone(),
            owner_epoch,
            mounted,
            view,
            view_digest,
            generation,
            digest: *hash.finalize().as_bytes(),
            scope_lease,
            image_registry: self.state.certified_image_registry(),
            phase: AtomicU8::new(PREVIEW_FRESH),
        }))
    }

    /// Revalidate the fresh mount after compiler work or waiting without a
    /// checkout. Retained renderer identity never substitutes for this fence.
    pub fn validate_activation_preview_admission(
        &mut self,
        admission: &RuntimeActivationPreviewAdmission,
    ) -> Result<(), ResidentError> {
        self.settle_dropped_custody();
        self.validate_mounted_activation_input(&admission.mounted)?;
        if !Arc::ptr_eq(&admission.owner, self.state.admission_owner())
            || admission.owner_epoch != self.state.admission_owner().epoch()
            || self.state.compile_view_digest_in(admission.mounted.scope)
                != Some(admission.view_digest)
            || admission.is_consumed()
        {
            return Err(ResidentError::ActivationPreviewRefused {
                binding: admission.mounted.binding,
            });
        }
        if self.state.mount_cancelled(self.run_context.resource_scope) {
            return Err(PreparedRuntimeError::Cancelled.into());
        }
        admission
            .with_open_sources(|| ())
            .map_err(SessionError::SourceAdmission)?;
        Ok(())
    }

    /// Run only a sealed pure preview of this exact original committed root.
    #[tracing::instrument(name = "activation_renderer_install", skip_all, fields(renderer_owner = Arc::as_ptr(&compiled.renderer) as usize, original_execution = ?compiled.admission().original_execution_digest(), original_display = ?compiled.admission().original_context_digest(), session = %self.state.lib().session_id(), binding = compiled.admission().mounted.binding.raw(), scope = ?compiled.admission().scope_lease.scope(), bundle_target = compiled.renderer.native.target_image_instance(), native_images = ?compiled.renderer.native.image_instances()))]
    pub fn run_activation_preview(
        &mut self,
        compiled: CompiledActivationPreview,
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
    ) -> Result<ResidentOutcome, ResidentError> {
        self.settle_dropped_custody();
        let CompiledActivationPreview { bound, renderer } = compiled;
        let ActivationRendererNative::Renderable(images) = &renderer.native else {
            return Err(PreparedRuntimeError::certified_target_owners().into());
        };
        let admission = bound.admission();
        let mounted = &admission.mounted;
        self.validate_mounted_activation_input(mounted)?;
        if !Arc::ptr_eq(&admission.owner, self.state.admission_owner())
            || admission.owner_epoch != self.state.admission_owner().epoch()
            || self.state.compile_view_digest_in(mounted.scope) != Some(admission.view_digest)
            || renderer.proof.original_context_digest() != mounted.renderer_owner.identity
            || !admission.matches_original_display(&renderer.proof)
            || !renderer.proof.matches_input(&mounted.interface)
            || !renderer.proof.matches_target(&renderer.compiled.prepared())
            || renderer
                .compiled
                .certification
                .as_ref()
                .is_none_or(|certification| {
                    certification
                        .checked_activation_preview()
                        .is_none_or(|proof| !Arc::ptr_eq(proof, &renderer.proof))
                })
        {
            return Err(ResidentError::ActivationPreviewRefused {
                binding: mounted.binding,
            });
        }
        renderer
            .proof
            .validate_table(&renderer.compiled.table())
            .map_err(SessionError::Compile)?;
        renderer
            .proof
            .validate_yield_sites(&renderer.compiled.asks)
            .map_err(SessionError::Compile)?;
        if self.state.mount_cancelled(self.run_context.resource_scope) {
            return Err(PreparedRuntimeError::Cancelled.into());
        }
        self.state
            .validate_lexical_scope_lease(admission.scope_lease.scope(), &admission.scope_lease)?;
        // Preview provenance retains its current-scope contract. Its executable
        // admission belongs to the separately issued detached scope below.
        // Binding claimed the admission exactly once; neither provenance
        // admission nor lease validation spends it.
        let provenance_admission = self.admit_turn_code_with_images_in(
            self.run_context.lexical_scope,
            renderer.compiled.code(),
            TurnInstallationAdmission::ActivationPreviewFresh(admission),
            Some(images),
        )?;
        let provenance = self.provenance_for(&provenance_admission)?;
        drop(provenance_admission);
        self.state
            .source_transaction
            .as_ref()
            .ok_or(super::SourceAdmissionError::MissingTransaction)
            .and_then(|source| {
                source.admit_original(
                    &mounted.original_source,
                    Some(admission.scope_lease.clone()),
                )
            })
            .map_err(SessionError::SourceAdmission)?;
        // The authoritative spend follows every non-consuming admission and
        // lease check. A refusal after this point leaves the admission spent;
        // that is fail-closed and cannot be resealed.
        let spent = bound.try_consume()?;
        let execution_admission = self.admit_turn_code_with_images_in(
            admission.scope_lease.scope(),
            renderer.compiled.code(),
            TurnInstallationAdmission::ActivationPreviewSpent(&spent),
            Some(images),
        )?;
        self.run_prepared_for_purpose(
            execution_admission,
            PreparedTurnMode::Value(ResultObservation::Presentation),
            Some(mounted.handle),
            PreparedExecutionPurpose::HostActivationPreview {
                lease: admission.scope_lease.clone(),
                images,
            },
            provenance,
            settlement,
        )
    }

    /// The live prepared bindings a later turn compiles against
    /// ([`PersistentSession::prepared_retained`]).
    #[must_use]
    pub fn prepared_retained(&self) -> Vec<(SymbolIdentity, u64)> {
        self.state.prepared_retained()
    }

    /// The prepared arm of every resident turn: install the turn's program
    /// against the session's live prepared bindings, run its settled scaffold
    /// on the eval thread, and either return the observed value, bind it
    /// into the persistent binding store, or report the suspension whose frame the machine
    /// parked.
    fn run_prepared(
        &mut self,
        code: TurnCode<'_>,
        mode: PreparedTurnMode<'_>,
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
    ) -> Result<ResidentOutcome, ResidentError> {
        self.run_prepared_with_images(code, mode, None, settlement)
    }

    /// Consume images prepared before checkout. The checked execution owns
    /// the disposition and generation. Resolution still checks the exact
    /// linked target and every live slot before the machine can install it.
    pub fn run_checked_item_with_images(
        &mut self,
        code: TurnCode<'_>,
        binders: &[BoundBinder],
        images: CheckedItemImages,
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
    ) -> Result<ResidentOutcome, ResidentError> {
        use tidepool_toolchain::checked_cell::CheckedPlannedCellSlot as Slot;
        let execution = code
            .certification()
            .and_then(|c| c.checked_execution())
            .ok_or_else(PreparedRuntimeError::certified_target_owners)?;
        let mode = match (execution.placement(), binders) {
            (Slot::Expression | Slot::Bind { .. }, []) => {
                PreparedTurnMode::Value(ResultObservation::Discard)
            }
            (Slot::Bind { value }, [binder]) => PreparedTurnMode::Binding {
                binder,
                generation: Generation(*value),
            },
            (Slot::Bind { value }, binders) => PreparedTurnMode::Projected {
                binders,
                generation: Generation(*value),
            },
            _ => return Err(PreparedRuntimeError::certified_target_owners().into()),
        };
        self.run_prepared_with_images(code, mode, Some(&images.0), settlement)
    }

    fn run_prepared_with_images(
        &mut self,
        code: TurnCode<'_>,
        mode: PreparedTurnMode<'_>,
        images: Option<&NativeImageBundle>,
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
    ) -> Result<ResidentOutcome, ResidentError> {
        self.observe_native_phase("before_resolve");
        let mut measurement =
            timing::InvocationTiming::start_diagnostic_summary("runtime.native_turn", "resolve");
        self.state.validate_new_binding_ids(binding_ids_of(&mode))?;
        let admission = self.admit_turn_code_with_images_in(
            self.run_context.lexical_scope,
            code,
            TurnInstallationAdmission::Compilation,
            images,
        )?;
        measurement.advance("provenance");
        let provenance = self.provenance_for(&admission)?;
        measurement.advance("checked_start");
        let checked = checked_turn_plan(
            admission.code.certification.as_ref(),
            admission.code.prepared(),
            admission.code.table(),
            &mode,
        )?;
        let lexical_scope = self.run_context.lexical_scope;
        let checked = checked
            .map(|checked| checked.start(&self.state, lexical_scope))
            .transpose()?;
        measurement.advance("install_execute_complete");
        let result = self.run_prepared_for_purpose(
            admission,
            mode,
            None,
            PreparedExecutionPurpose::Authored {
                ticket: checked,
                images,
            },
            provenance,
            settlement,
        );
        measurement.finish(result.is_ok());
        result
    }

    fn run_prepared_for_purpose(
        &mut self,
        admission: AdmittedTurnCode<'_>,
        mode: PreparedTurnMode<'_>,
        argument: Option<PreparedHandle>,
        purpose: PreparedExecutionPurpose<'_>,
        provenance: PreparedProgramProvenance,
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
    ) -> Result<ResidentOutcome, ResidentError> {
        let mut measurement = timing::InvocationTiming::start_diagnostic_summary(
            "runtime.native_execution",
            "admit_purpose",
        );
        let (checked, lexical_scope, _execution_scope_lease, retained_images) = match purpose {
            PreparedExecutionPurpose::Authored { ticket, images } => {
                if admission.scope != self.run_context.lexical_scope {
                    return Err(PreparedRuntimeError::SourceScopeAdmission.into());
                }
                (ticket, admission.scope, None, images)
            }
            PreparedExecutionPurpose::HostActivationPreview { lease, images } => {
                if admission.scope != lease.scope() {
                    return Err(PreparedRuntimeError::SourceScopeAdmission.into());
                }
                (None, admission.scope, Some(lease), Some(images))
            }
        };
        if let PreparedTurnMode::Binding { generation, .. }
        | PreparedTurnMode::Projected { generation, .. } = &mode
        {
            // Claim the value-module identity before the turn runs.
            self.state.set_val_gen(*generation);
        }
        // Preview source instances belong to its detached authority, so dropping
        // that lease releases them without changing the public source plane.
        let install_prepared_started = std::time::Instant::now();
        measurement.advance("install");
        self.observe_native_phase("before_install");
        let InstalledAdmittedTurn {
            program,
            source_keys,
            provenance,
            _inputs: _installed_inputs,
        } = self.install_admitted_turn(
            admission,
            match retained_images {
                Some(bundle) => TurnImageAcquisition::Ready { bundle },
                None => TurnImageAcquisition::Compile,
            },
            provenance,
            checked.as_ref().map(|ticket| ticket.completion().as_ref()),
        )?;
        timing::record_stage(
            timing::NO_NODE,
            timing::NO_ROUND,
            timing::STAGE_INSTALL_PREPARED,
            install_prepared_started.elapsed(),
            0,
        );
        let realm = self.run_context.resource_scope;
        let plan = settle_plan_of(&mode);
        let park = ParkPolicy {
            principal: self.run_context.principal,
            effect_policy: self.state.effect_policy(),
            live_payload: self.state.live_payload_policy(),
        };
        let run_exec_started = std::time::Instant::now();
        measurement.advance("execute");
        self.observe_native_phase("before_execute");
        let ran = self.on_eval_thread(move |engine, table, handlers, captured| {
            Ok(settle_prepared(
                engine, program, realm, argument, plan, park, table, handlers, captured,
            ))
        });
        timing::record_stage(
            timing::NO_NODE,
            timing::NO_ROUND,
            timing::STAGE_RUN_EXEC,
            run_exec_started.elapsed(),
            0,
        );
        measurement.advance("settle_run");
        // The install-to-first-run gap this turn's `install_prepared` pinned
        // against is closed here, whatever `ran` turned out to be: a
        // completed or parked outcome is protected from here on by the
        // session's persistent roots or the parked frame's own evidence, and
        // a failed run has nothing left to protect.
        if let Some(engine) = self.state.prepared_mut() {
            engine.unpin(program);
        }
        let run = match ran {
            Ok(Ok(run)) => run,
            Ok(Err(error)) => {
                self.retire_failed_turn_source_instances(lexical_scope, &source_keys);
                return Err(error.into());
            }
            Err(error) => {
                self.retire_failed_turn_source_instances(lexical_scope, &source_keys);
                return Err(error);
            }
        };
        measurement.advance("complete");
        let completed = self.complete_prepared(
            run,
            mode,
            program,
            lexical_scope,
            provenance,
            None,
            checked
                .as_ref()
                .map(|ticket| HoleCheckedAuthority::Root(Arc::clone(ticket.completion())))
                .unwrap_or_default(),
            settlement,
        );
        if completed.is_ok() {
            if let Some(ticket) = checked {
                ticket.handoff();
            }
        }
        measurement.finish(completed.is_ok());
        completed
    }

    fn install_admitted_turn<'a>(
        &mut self,
        admission: AdmittedTurnCode<'a>,
        images: TurnImageAcquisition<'_>,
        provenance: PreparedProgramProvenance,
        checked: Option<&CheckedTurnCompletion>,
    ) -> Result<InstalledAdmittedTurn<'a>, ResidentError> {
        if !Arc::ptr_eq(&provenance.code_owner, &admission.code.provenance) {
            return Err(ResidentError::ProvenanceCodeOwnerMismatch);
        }
        let AdmittedTurnCode {
            code,
            scope,
            resolved,
        } = admission;
        let _source_claim = self
            .state
            .admit_source_work_in(scope)
            .map_err(SessionError::from)?;
        if let TurnImageAcquisition::Ready { bundle } = images {
            let shares_plan = match (&resolved, bundle.native_plan(&code)?) {
                (NativeTurnAdmission::Native(resolved), NativeImagePlan::Checked(held)) => {
                    resolved.shares_plan(held)
                }
                (NativeTurnAdmission::Closed { plan, .. }, NativeImagePlan::Closed(held)) => {
                    Arc::ptr_eq(plan, held)
                }
                _ => false,
            };
            if !shares_plan {
                return Err(PreparedRuntimeError::MissingPreparedNativeImage.into());
            }
        }
        let (metadata, sites, prepared, certification) = code.into_parts();
        let (program, source_keys, native_sources) = match resolved {
            NativeTurnAdmission::Closed { plan, origin } => match checked {
                Some(checked) => {
                    checked.install_closed_turn_in(&mut self.state, scope, &metadata, &plan)?
                }
                None => self
                    .state
                    .install_closed_turn_in(scope, &metadata, &plan, &origin)?,
            }
            .into_parts(),
            NativeTurnAdmission::Native(resolved) => match checked {
                Some(checked) => {
                    checked.install_native_turn_in(&mut self.state, scope, &metadata, resolved)?
                }
                None => self
                    .state
                    .install_native_turn_in(scope, &metadata, resolved)?,
            }
            .into_parts(),
            NativeTurnAdmission::Portable => {
                if matches!(images, TurnImageAcquisition::Ready { .. }) {
                    return Err(PreparedRuntimeError::certified_target_owners().into());
                }
                let (program, native_sources) =
                    self.install_prepared_with_sources(Arc::unwrap_or_clone(prepared), &metadata)?;
                (program, Default::default(), native_sources)
            }
        };
        // Every fallible metadata check preceded installation. Runtime sources
        // come only from this exact installed outcome; missing evidence is Unknown.
        let mut provenance = provenance.metadata;
        let sealed = Arc::make_mut(&mut provenance);
        sealed.original_sources = native_sources;
        sealed
            .original_sources
            .complete_keys(sealed.sites.keys().copied());
        Ok(InstalledAdmittedTurn {
            program,
            source_keys,
            provenance,
            _inputs: (metadata, sites, certification),
        })
    }

    /// Install the prepared root in the actor's existing scope. Recovery
    /// supplies source authority only after its owner transfer commits.
    pub fn prepare_startup_entry(
        &mut self,
        entry: &super::PreparedSourceEntry,
    ) -> Result<PreparedStartupEntry, ResidentError> {
        self.settle_dropped_custody();
        let scope = self.run_context.lexical_scope;
        self.state
            .admit_source_work_in(scope)
            .map_err(SessionError::SourceAdmission)?;
        let origin = self.captured_source_origin()?;
        self.install_prepared_startup_in(scope, entry, origin)
    }

    fn captured_source_origin(&self) -> Result<CapturedSourceOrigin, ResidentError> {
        let transaction =
            self.state
                .source_transaction
                .as_ref()
                .ok_or(SessionError::SourceAdmission(
                    super::SourceAdmissionError::MissingTransaction,
                ))?;
        CapturedSourceOrigin::capture(transaction)
            .map_err(|error| SessionError::SourceAdmission(error).into())
    }

    #[cfg(test)]
    fn prepare_startup_entry_installed(
        &mut self,
        code: TurnCode<'_>,
        identity: StartupCompileIdentity,
    ) -> Result<PreparedStartupEntry, ResidentError> {
        self.settle_dropped_custody();
        let admission = self.admit_turn_code_in(
            self.run_context.lexical_scope,
            code,
            TurnInstallationAdmission::Compilation,
        )?;
        self.install_startup(admission, identity)
    }

    /// Install closed compiler-owned code into a fresh runtime domain. The
    /// current transaction supplies the actual source authority; immutable code
    /// reuse never substitutes for that admission or reuses a live dispatcher.
    pub fn prepare_source_startup_entry(
        &mut self,
        source_entry: &super::PreparedSourceEntry,
    ) -> Result<PreparedSourceStartupEntry, ResidentError> {
        self.settle_dropped_custody();
        let origin = self.captured_source_origin()?;
        let installation_scope = self.state.mint_isolated_scope_with_lease()?;
        let entry = self.install_prepared_startup_in(
            installation_scope.scope(),
            source_entry,
            origin.clone(),
        )?;
        Ok(PreparedSourceStartupEntry {
            installation_scope,
            original_source: origin.0,
            entry,
        })
    }

    fn install_prepared_startup_in(
        &mut self,
        scope: ScopeId,
        entry: &super::PreparedSourceEntry,
        origin: CapturedSourceOrigin,
    ) -> Result<PreparedStartupEntry, ResidentError> {
        let admission = AdmittedTurnCode {
            code: entry.compiled().code(),
            scope,
            resolved: NativeTurnAdmission::Closed {
                plan: Arc::clone(&entry.native),
                origin,
            },
        };
        let identity =
            StartupCompileIdentity::Issued(entry.ordinary_original_compile_input().clone());
        self.install_startup(admission, identity)
    }

    fn install_startup(
        &mut self,
        admission: AdmittedTurnCode<'_>,
        compile_identity: StartupCompileIdentity,
    ) -> Result<PreparedStartupEntry, ResidentError> {
        let scope = admission.scope;
        if self.state.public_visibility_snapshot_in(scope).is_none() {
            return Err(PreparedRuntimeError::SourceScopeAdmission.into());
        }
        let provenance = self.provenance_for(&admission)?;
        let InstalledAdmittedTurn {
            program,
            source_keys,
            provenance,
            _inputs: _installed_inputs,
        } =
            self.install_admitted_turn(admission, TurnImageAcquisition::Compile, provenance, None)?;
        let admitted = self
            .state
            .public_visibility_snapshot_in(scope)
            .expect("installation preserves its live lexical scope");
        Ok(PreparedStartupEntry {
            program: Some(program),
            source_keys,
            provenance,
            admitted,
            realm: self.run_context.resource_scope,
            cleanup: Arc::clone(&self.custody_cleanup),
            compile_identity,
            _lease: self.lease_bindings(&[]),
        })
    }

    pub fn run_source_startup_entry(
        &mut self,
        entry: PreparedSourceStartupEntry,
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
    ) -> Result<ResidentOutcome, ResidentError> {
        if self.run_context.lexical_scope != entry.installation_scope.scope() {
            return Err(ResidentError::StaleStartupEntry);
        }
        let transaction =
            self.state
                .source_transaction
                .as_ref()
                .ok_or(SessionError::SourceAdmission(
                    super::SourceAdmissionError::MissingTransaction,
                ))?;
        let source = transaction
            .admitted_original_source()
            .map_err(SessionError::SourceAdmission)?;
        // Canonical live issuer identity, independent of compiler bytes or cache keys.
        if !Arc::ptr_eq(&source, &entry.original_source) {
            return Err(SessionError::SourceAdmission(
                super::SourceAdmissionError::DifferentOriginalSource,
            )
            .into());
        }
        self.state
            .admit_source_work_in(entry.installation_scope.scope())
            .map_err(SessionError::SourceAdmission)?;
        self.state.validate_lexical_scope_lease(
            entry.installation_scope.scope(),
            &entry.installation_scope,
        )?;
        self.run_startup_entry(entry.entry, settlement)
    }

    /// Consume the original startup capsule under the admitted actor's current
    /// principal and effect policy. Durable publication may advance its public
    /// epoch and declaration tip: execution uses the retained installed program,
    /// with no compiler lookup. Native bindings and source instances remain exact.
    pub fn run_startup_entry(
        &mut self,
        mut entry: PreparedStartupEntry,
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
    ) -> Result<ResidentOutcome, ResidentError> {
        self.settle_dropped_custody();
        if !Arc::ptr_eq(&entry.cleanup, &self.custody_cleanup) {
            return Err(ResidentError::ForeignCustody);
        }
        let scope = self.run_context.lexical_scope;
        let current = self
            .state
            .public_visibility_snapshot_in(scope)
            .ok_or(ResidentError::StaleStartupEntry)?;
        if entry.realm != self.run_context.resource_scope
            || current.scope != entry.admitted.scope
            || current.machine_incarnation != entry.admitted.machine_incarnation
            || current.bindings != entry.admitted.bindings
            || current.source_instances != entry.admitted.source_instances
            || current.source_selection != entry.admitted.source_selection
        {
            return Err(ResidentError::StaleStartupEntry);
        }
        let program = entry.program.expect("startup capsule consumes once");
        let provenance = Arc::clone(&entry.provenance);
        let realm = entry.realm;
        let park = ParkPolicy {
            principal: self.run_context.principal,
            effect_policy: self.state.effect_policy(),
            live_payload: self.state.live_payload_policy(),
        };
        let ran = self.on_eval_thread(move |engine, table, handlers, captured| {
            Ok(settle_prepared(
                engine,
                program,
                realm,
                None,
                SettlePlan::Observe,
                park,
                table,
                handlers,
                captured,
            ))
        });
        let run = match ran.and_then(|run| run.map_err(ResidentError::from)) {
            Ok(run) => run,
            Err(error) => {
                drop(entry);
                self.settle_dropped_custody();
                return Err(error);
            }
        };
        // Evaluation now owns its returned value or parked frame. Until this
        // handoff, the capsule also guards unwinds on the calling thread.
        entry.program = None;
        entry.source_keys = Default::default();
        if let Some(engine) = self.state.prepared_mut() {
            engine.unpin(program);
        }
        self.complete_prepared(
            run,
            PreparedTurnMode::Value(ResultObservation::Presentation),
            program,
            scope,
            provenance,
            None,
            HoleCheckedAuthority::None,
            settlement,
        )
    }

    /// Finish one prepared run on the session thread, whichever entry
    /// produced it: bind or return a completed value per `mode`, or classify a
    /// parked suspension. `resumed` names the hole this run answered (a
    /// resume) and is retired on a real outcome; `None` for a fresh turn.
    fn complete_prepared(
        &mut self,
        run: PreparedRun,
        mode: PreparedTurnMode<'_>,
        program: ProgramId,
        lexical_scope: ScopeId,
        provenance: Arc<ProgramProvenance>,
        resumed: Option<&str>,
        checked: HoleCheckedAuthority,
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
    ) -> Result<ResidentOutcome, ResidentError> {
        self.observe_native_phase("before_capture_or_park");
        let mut measurement = timing::InvocationTiming::start_diagnostic_summary(
            "runtime.native_completion",
            "capture_or_park",
        );
        let seed = hole_seed_of(&mode, lexical_scope, checked.clone());
        if let HoleCheckedAuthority::BorrowedChild(child) = &checked {
            #[cfg(test)]
            if let Some(borrow) = &child.checked {
                borrow.wait_at_completion_admission();
            }
            if let Err(rejection) = self.validate_child_callback(child) {
                let cleanup = self.dispose_rejected_child_run(run, resumed, seed, provenance);
                return Err(match cleanup {
                    Ok(()) => rejection,
                    Err(cleanup) => ResidentError::ChildCallbackCleanup {
                        rejection: Box::new(rejection),
                        cleanup: Box::new(cleanup),
                    },
                });
            }
        }
        let mut captured = None;
        let outcome = match run {
            PreparedRun::Done { handle, value } => {
                let engine = self.state.require_prepared()?;
                match mode {
                    PreparedTurnMode::Value(_) => {
                        engine.release(handle);
                        if let Some(checked) = checked.root() {
                            let ticket = checked.capture_ticket()?;
                            ticket
                                .execution()
                                .validate_bound_binders(&[])
                                .map_err(SessionError::from)?;
                            if ticket.scope() != lexical_scope {
                                return Err(SessionError::StaleStagedDeclaration.into());
                            }
                            captured = Some(CapturedCheckedValues {
                                ticket,
                                values: CapturedCheckedValueSet {
                                    payload: CapturedCheckedValuePayload::Empty,
                                    provenance: Arc::clone(&provenance),
                                },
                            });
                        }
                    }
                    PreparedTurnMode::Binding { binder, generation } => {
                        captured = self
                            .bind_prepared(
                                lexical_scope,
                                generation,
                                &[(binder, handle)],
                                match checked.root() {
                                    Some(completion) => {
                                        PreparedBindingInstall::CheckedTurn(completion)
                                    }
                                    None => PreparedBindingInstall::Turn(program),
                                },
                                &provenance,
                                settlement,
                            )?
                            .into_checked()?;
                    }
                    PreparedTurnMode::Projected { .. } => {
                        // The eval thread splits a projected tuple
                        // (`SettlePlan::Project`); a whole value here is a
                        // settlement mismatch.
                        engine.release(handle);
                        if let Some(checked) = checked.root() {
                            checked.fail();
                        }
                        return Err(PreparedRuntimeError::UnsettledEntry {
                            program,
                            detail: "a whole-value settlement for a pattern turn",
                        }
                        .into());
                    }
                }
                self.classify_parked(ParkedRun::CompletedValue(value), resumed, seed, provenance)
            }
            PreparedRun::Projected { fields } => {
                let PreparedTurnMode::Projected {
                    binders,
                    generation,
                } = mode
                else {
                    if let Some(engine) = self.state.prepared_mut() {
                        engine.release_all(fields);
                    }
                    if let Some(checked) = checked.root() {
                        checked.fail();
                    }
                    return Err(PreparedRuntimeError::UnsettledEntry {
                        program,
                        detail: "a projected settlement for a non-pattern turn",
                    }
                    .into());
                };
                if fields.len() != binders.len() {
                    let fields_len = fields.len();
                    if let Some(engine) = self.state.prepared_mut() {
                        engine.release_all(fields);
                    }
                    if let Some(checked) = checked.root() {
                        checked.fail();
                    }
                    return Err(PreparedRuntimeError::ProjectionShape {
                        binders: binders.len(),
                        fields: fields_len,
                    }
                    .into());
                }
                let bound: Vec<(&BoundBinder, PreparedHandle)> =
                    binders.iter().zip(fields).collect();
                captured = self
                    .bind_prepared(
                        lexical_scope,
                        generation,
                        &bound,
                        match checked.root() {
                            Some(completion) => PreparedBindingInstall::CheckedTurn(completion),
                            None => PreparedBindingInstall::Turn(program),
                        },
                        &provenance,
                        settlement,
                    )?
                    .into_checked()?;
                self.classify_parked(ParkedRun::CompletedValue(None), resumed, seed, provenance)
            }
            PreparedRun::Suspended {
                id,
                request,
                context,
            } => {
                // The frame is parked in the machine's ledger; the hole
                // carries the turn's completion obligation forward.
                if let Some(checked) = checked.root() {
                    checked.park(lexical_scope)?;
                }
                self.classify_parked(
                    ParkedRun::Suspended {
                        id,
                        request,
                        context,
                    },
                    resumed,
                    seed,
                    provenance,
                )
            }
            PreparedRun::Deferred {
                id,
                request,
                context,
                work,
            } => {
                if let Some(checked) = checked.root() {
                    checked.park(lexical_scope)?;
                }
                self.classify_parked(
                    ParkedRun::Deferred {
                        id,
                        request,
                        context,
                        work,
                    },
                    resumed,
                    seed,
                    provenance,
                )
            }
        };
        // The between-turn quiescent point: a fresh or resumed turn that
        // settled or parked just released whatever it retired-in-place, so
        // this is where a major collection -- if the collection policy
        // judges one due (install-count window closed, or root-block bytes
        // grew enough since the last one) and the machine happens to be
        // quiescent -- drains its retirement receipt. Most turns are not
        // due and this returns immediately without touching the machine
        // (`PreparedEngine::quiesce_and_collect`). Not reached on an error
        // path above -- an aborted/failed turn leaves nothing settled to
        // quiesce over, and the next successful turn drains instead. A
        // collection failure (anything but "not quiescent yet") is this
        // turn's failure.
        measurement.advance("collection");
        self.observe_native_phase("before_collection");
        if let Some(engine) = self.state.prepared_mut() {
            if engine.disposition() == tidepool_codegen::machine::MachineDisposition::Reusable {
                let result = engine.quiesce_and_collect();
                tracing::debug!(target: "exomonad_harness::timing",
                    timing_kind = "native_collection", outcome = ?result.as_ref().ok(),
                    failed = result.is_err(), current_old_bytes = engine.current_old_bytes(),
                    last_major_live_old_bytes = (engine.heap_stats().gc_count > 0).then(|| engine.old_bytes()),
                    major_collections = engine.heap_stats().gc_count,
                    "native collection observation");
                if let Err(error) = result {
                    measurement.finish(false);
                    return Err(ResidentError::turn_finalization(outcome, error.into()));
                }
            }
        }
        self.observe_native_phase("after_collection");
        measurement.advance("capture_settlement");
        if matches!(
            &outcome,
            ResidentOutcome::Completed { .. } | ResidentOutcome::CompletedWithoutResult { .. }
        ) {
            if let Some(captured) = captured {
                let (ticket, values) = captured.into_parts();
                let settled = match ticket.settle(&mut self.state, values) {
                    Ok(settled) => settled,
                    Err(error) => {
                        return Err(ResidentError::turn_finalization(outcome, error.into()));
                    }
                };
                if let super::admission::CheckedCaptureSettlement::Discarded(bindings) = settled {
                    self.settle_dropped_custody();
                    measurement.finish(true);
                    return Ok(match outcome {
                        ResidentOutcome::Completed { output, result } => {
                            ResidentOutcome::SupersededReturn {
                                output,
                                result: Some(result),
                                bindings,
                            }
                        }
                        ResidentOutcome::CompletedWithoutResult { output } => {
                            ResidentOutcome::SupersededReturn {
                                output,
                                result: None,
                                bindings,
                            }
                        }
                        _ => unreachable!("capture settles only a completed return"),
                    });
                }
            }
        }
        measurement.finish(true);
        Ok(outcome)
    }

    /// Bind retained prepared handles into the persistent binding store at `scope`, one
    /// entry per `(binder, handle)`, all at `generation`. Every handle is
    /// adopted into the machine's ROOT scope first (no resource-scope close releases
    /// it), so the binding owns its lifetime and scope retirement releases
    /// it. The lexical scope is validated before any handle is adopted; a
    /// failure releases every handle not yet bound, so nothing is left rooted
    /// outside both the resource-scope registry and the binding table.
    fn bind_prepared(
        &mut self,
        scope: ScopeId,
        generation: Generation,
        bound: &[(&BoundBinder, PreparedHandle)],
        install: PreparedBindingInstall<'_>,
        provenance: &Arc<ProgramProvenance>,
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
    ) -> Result<PreparedBindingCapture, ResidentError> {
        if let PreparedBindingInstall::Host(host) = &install {
            let valid = bound.len() == 1 && host.reservation.matches(scope, generation, bound[0].0);
            let fresh = if valid {
                host.reservation
                    .validate_target(&self.state, scope, &bound[0].0.name)
            } else {
                Err(SessionError::StaleStagedDeclaration)
            };
            if let Err(error) = fresh {
                if let Some(engine) = self.state.prepared_mut() {
                    engine.release_all(bound.iter().map(|(_, handle)| *handle));
                }
                return Err(error.into());
            }
        }
        if let PreparedBindingInstall::Host(host) = &install {
            let staged = &host.interface;
            let validated = self
                .state
                .validate_staged_value_interface(staged)
                .and_then(|()| {
                    if staged.module() != SessionModule::val(generation)
                        || bound
                            .iter()
                            .any(|(binder, _)| binder.module != staged.module().module_name())
                    {
                        Err(SessionError::StaleStagedDeclaration)
                    } else {
                        Ok(())
                    }
                });
            if let Err(error) = validated {
                if let Some(engine) = self.state.prepared_mut() {
                    engine.release_all(bound.iter().map(|(_, handle)| *handle));
                }
                return Err(error.into());
            }
        }
        let binders = bound.iter().map(|(binder, _)| *binder).collect::<Vec<_>>();
        let overlay_validation = match &install {
            PreparedBindingInstall::CheckedTurn(completion) => completion
                .validates_private_overlay(&self.state, scope, &binders)
                .map(|private| private.then_some(completion)),
            _ => Ok(None),
        };
        let private_overlay = match overlay_validation {
            Ok(completion) => completion,
            Err(error) => {
                if let PreparedBindingInstall::CheckedTurn(completion) = &install {
                    completion.fail();
                }
                if let Some(engine) = self.state.prepared_mut() {
                    engine.release_all(bound.iter().map(|(_, handle)| *handle));
                }
                return Err(error.into());
            }
        };
        let capture_preflight = (|| -> Result<_, SessionError> {
            let PreparedBindingInstall::CheckedTurn(completion) = &install else {
                return Ok(None);
            };
            let ticket = completion.capture_ticket()?;
            if ticket.scope() != scope || ticket.execution().generation() != Some(generation.0) {
                return Err(SessionError::StaleStagedDeclaration);
            }
            ticket.execution().validate_bound_binders(
                &binders
                    .iter()
                    .map(|binder| super::turn::encode_bound_binder_authority(binder))
                    .collect::<Vec<_>>(),
            )?;
            let stage = CheckedCaptureStage::prepare(&self.state, &ticket)?;
            Ok(Some((ticket, stage)))
        })();
        let (ticket, mut checked_stage) = match capture_preflight {
            Ok(Some((ticket, stage))) => (Some(ticket), Some(stage)),
            Ok(None) => (None, None),
            Err(error) => {
                if let Some(engine) = self.state.prepared_mut() {
                    engine.release_all(bound.iter().map(|(_, handle)| *handle));
                }
                return Err(error.into());
            }
        };
        let scope_is_live = self.state.scope_tree().is_live(scope);
        let engine = self.state.require_prepared()?;
        if !scope_is_live {
            engine.release_all(bound.iter().map(|(_, handle)| *handle));
            return Err(SessionError::DeadScope(scope).into());
        }
        let unit = match &install {
            PreparedBindingInstall::Turn(program) => {
                engine.entry_unit(*program).unwrap_or_default()
            }
            PreparedBindingInstall::CheckedTurn(_) | PreparedBindingInstall::Host(_) => {
                "main".to_owned()
            }
        };
        for (_, handle) in bound {
            if !engine.adopt(*handle) {
                engine.release_all(bound.iter().map(|(_, handle)| *handle));
                return Err(PreparedRuntimeError::Run(
                    tidepool_codegen::prepared_program::ExecutionError::UnknownPreparedHandle,
                )
                .into());
            }
        }
        let mut entries = Vec::with_capacity(bound.len());
        for (binder, handle) in bound {
            // The identity a later turn's `GlobalDecl` names when it imports
            // this binder: its thin value module and name.
            let identity = SymbolIdentity {
                unit: unit.clone(),
                module: binder.module.clone(),
                namespace: "value".into(),
                occurrence: binder.name.clone(),
                record_parent: None,
            };
            let entry = BindingEntry {
                name: BindingName(binder.name.clone()),
                id: SessionVarId::from_extract(binder.var_id),
                module: SessionModule::val(generation),
                value: BoundValue {
                    handle: *handle,
                    identity,
                },
                type_display: Some(binder.type_display.clone()),
                defining_expr: None,
                scope,
            };
            entries.push(entry);
        }
        if let Some(ticket) = ticket {
            // The completed result owns its roots while compiler and runtime
            // publication are prepared. No binding is visible yet.
            if private_overlay.is_none() {
                engine.release_all(entries.iter().map(|entry| entry.value.handle));
                return Err(SessionError::WorldCellRequiresServicePreparation.into());
            }
            let stage = checked_stage.take().expect("checked capture stage");
            let values = entries
                .into_iter()
                .map(|entry| CapturedCheckedValue {
                    binding_lease: Arc::new(
                        self.state.lease_binding_ids(std::iter::once(entry.id)),
                    ),
                    custody: RootCustody::new(
                        entry.value.handle.raw(),
                        self.custody_cleanup.clone(),
                        Arc::clone(provenance),
                    ),
                    entry,
                })
                .collect();
            return Ok(PreparedBindingCapture::Checked(CapturedCheckedValues {
                ticket,
                values: CapturedCheckedValueSet {
                    payload: CapturedCheckedValuePayload::Values { stage, values },
                    provenance: Arc::clone(provenance),
                },
            }));
        }
        let mut host_capture = HostBindingCapture::Ordinary;
        if let PreparedBindingInstall::Host(HostBindingInstall {
            private_input: Some(private_input),
            reservation,
            ..
        }) = &install
        {
            let execution = private_input.admission();
            if execution.private_scope() != scope
                || !Arc::ptr_eq(&execution.owner, self.state.admission_owner())
                || execution.owner_epoch != self.state.admission_owner().epoch()
                || entries.len() != 1
                || self.state.bindings().get(entries[0].id).is_some()
                || reservation
                    .validate_target(&self.state, scope, &entries[0].name.0)
                    .is_err()
            {
                if let Some(engine) = self.state.prepared_mut() {
                    engine.release_all(entries.into_iter().map(|entry| entry.value.handle));
                }
                return Err(SessionError::StaleStagedDeclaration.into());
            }
            // Explicit input is never a logical declaration/value head. It
            // must not retract a declaration with the same spelling.
            let id = entries[0].id;
            let entry = entries.pop().expect("one private host entry");
            let handle = entry.value.handle;
            let snapshot =
                match self
                    .state
                    .bind_in_with_scope_snapshot(scope, entry, &execution.owner_stamp())
                {
                    Ok(snapshot) => snapshot,
                    Err(error) => {
                        if let Some(engine) = self.state.prepared_mut() {
                            engine.release(handle);
                        }
                        return Err(error.into());
                    }
                };
            host_capture = HostBindingCapture::Private(snapshot);
            if private_input.is_hidden() {
                self.hidden_host_bindings
                    .insert(id, HiddenHostBinding::PrivateInput);
            }
        } else if matches!(&install, PreparedBindingInstall::Host(_)) {
            let entry = entries.pop().expect("one reserved host binding");
            let handle = entry.value.handle;
            if let Err(error) = self.state.bind_in(scope, entry) {
                if let Some(engine) = self.state.prepared_mut() {
                    engine.release(handle);
                }
                return Err(error.into());
            }
        } else {
            self.state
                .bind_replacing_decls_in(scope, entries, settlement)?;
        }
        if let Some(stage) = checked_stage {
            stage.commit(&mut self.state);
        }
        // Checked row publication and provenance accompany the actual binding
        // mutation under this same exclusive resident checkout.
        let host = match install {
            PreparedBindingInstall::Host(host) => {
                self.state.commit_staged_value_interface(host.interface);
                true
            }
            PreparedBindingInstall::Turn(_) | PreparedBindingInstall::CheckedTurn(_) => false,
        };
        for (binder, _) in bound {
            self.state
                .record_binding_provenance(binder.var_id, Arc::clone(provenance));
            if matches!(&host_capture, HostBindingCapture::Ordinary) {
                self.advance_public_visibility(scope);
            }
        }
        self.state.set_val_gen(generation);
        Ok(if host {
            PreparedBindingCapture::Host(host_capture)
        } else {
            PreparedBindingCapture::Ordinary
        })
    }

    fn run_transient_with_sites(
        &mut self,
        _name_hint: &str,
        code: TurnCode<'_>,
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
    ) -> Result<ResidentOutcome, ResidentError> {
        self.run_prepared(
            code,
            PreparedTurnMode::Value(ResultObservation::Presentation),
            settlement,
        )
    }

    /// Run a persistent-binding BIND turn (`x <- e`): seed the env from prior bindings,
    /// add the fragment, and drive it through the suspendable BIND path
    /// (tenure-on-completion). On completion, materialize `binder` into the value
    /// store at `gen` (the SAME generation the extract stamped into
    /// `binder.module` — mint it once at compile, thread it here). A fork bind
    /// SUSPENDS here (no value yet); the returned [`ResidentHole::Binding`]
    /// carries `binder`/`gen` forward, so the eventual [`Self::resume`] on
    /// that hole materializes it without the caller re-supplying either.
    pub fn run_bind_with_sites(
        &mut self,
        name_hint: &str,
        code: TurnCode<'_>,
        binder: &BoundBinder,
        gen: Generation,
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
    ) -> Result<ResidentOutcome, ResidentError> {
        let _ = name_hint;
        self.run_prepared(
            code,
            PreparedTurnMode::Binding {
                binder,
                generation: gen,
            },
            settlement,
        )
    }

    /// Run one GHC-classified pattern bind and materialize every projected
    /// component atomically into the current lexical scope. The JIT owns tuple
    /// projection; Rust receives only GHC's binder metadata and never parses
    /// the authored pattern.
    pub fn run_projected_bind_with_sites(
        &mut self,
        _name_hint: &str,
        code: TurnCode<'_>,
        binders: &[BoundBinder],
        gen: Generation,
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
    ) -> Result<ResidentOutcome, ResidentError> {
        if binders.is_empty() {
            return Err(PreparedRuntimeError::ProjectionShape {
                binders: 0,
                fields: 0,
            }
            .into());
        }
        self.run_prepared(
            code,
            PreparedTurnMode::Projected {
                binders,
                generation: gen,
            },
            settlement,
        )
    }

    /// Apply a handle-rooted entry closure to an integer and run it as a new
    /// suspension-capable top-level computation under `realm`.
    ///
    /// This operation has a suspension-shaped result: a parked frame joins
    /// the ordinary continuation registry and can be resumed by identity in
    /// any order.
    ///
    /// `entry` is a `ValueHandle` over a tenured `Int -> Eff effects a` closure. It is
    /// applied through an `App(Var, Lit)` synthesis: `FINALIZED_VAR` (any
    /// `VarId` not otherwise bound in the fragment) resolves through an
    /// `ExternalEnv`-seeded slot over the entry's root, and the argument
    /// crosses as a bare unboxed `Lit`, so it does not depend on a
    /// caller-owned wrapper-constructor id. Execution goes through the
    /// canonical suspension entry and registry.
    ///
    /// **`realm` is the thread's, and it propagates.** `resume_continuation` replays
    /// a frame's OWN realm, so every later suspension of this thread parks under
    /// `realm` too — which is what makes `close_realm(realm)` a complete
    /// cancellation rather than a first-frame one.
    ///
    /// The result contract belongs to the entry program. The async adapter, for
    /// example, ends by suspending on `AsyncDoneWith`; actor startup can use the
    /// same rooted entry without acquiring a second execution primitive.
    pub fn run_rooted_entry(
        &mut self,
        name_hint: &str,
        entry: RootCustody,
        argument: i64,
        realm: RealmId,
        run_table: Option<&DataConTable>,
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
    ) -> Result<ResidentOutcome, ResidentError> {
        let outcome = self
            .run_rooted_entry_borrowed(name_hint, &entry, argument, realm, run_table, settlement)?;
        entry.into_transfer().commit();
        Ok(outcome)
    }

    /// Invoke one captured child callback. Refusal runs no callback body and
    /// leaves the parent frame untouched; its invocation drops callback custody.
    pub fn run_scoped_child_entry(
        &mut self,
        entry: RootCustody,
        argument: i64,
        realm: RealmId,
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
    ) -> Result<ResidentOutcome, ResidentError> {
        self.settle_dropped_custody();
        if !Arc::ptr_eq(&entry.cleanup.0, &self.custody_cleanup) {
            return Err(ResidentError::ForeignCustody);
        }
        let handle = entry.handle.expect("live custody contains its handle");
        let child = entry
            .child_borrow
            .as_ref()
            .ok_or(ResidentError::UnauthenticatedChildCallback)?;
        self.validate_child_callback(child)?;
        let outcome = self.run_rooted_entry_prepared(
            handle,
            argument,
            realm,
            None,
            Arc::clone(&entry.provenance),
            ResultObservation::Presentation,
            HoleCheckedAuthority::BorrowedChild(child.clone()),
            child.lexical_scope,
            settlement,
        )?;
        // Native apply borrows the callback handle. The settled result/frame
        // now roots its own reachability; release the invocation's input root.
        drop(entry);
        self.settle_dropped_custody();
        Ok(outcome)
    }

    /// Consume an authenticated receiver in its captured resource scope.
    pub fn run_request_receiver_entry(
        &mut self,
        entry: RequestReceiverEntry,
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
    ) -> Result<ResidentOutcome, ResidentError> {
        self.run_rooted_entry(
            "agent_request_receiver",
            entry.custody,
            0,
            entry.realm,
            None,
            settlement,
        )
    }

    /// Invoke retained code without transferring its root to the execution.
    pub fn run_rooted_entry_borrowed(
        &mut self,
        _name_hint: &str,
        entry: &RootCustody,
        argument: i64,
        realm: RealmId,
        run_table: Option<&DataConTable>,
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
    ) -> Result<ResidentOutcome, ResidentError> {
        self.run_rooted_entry_observed(
            entry,
            argument,
            realm,
            run_table,
            ResultObservation::Presentation,
            settlement,
        )
    }

    /// Invoke an installed internal dispatcher whose result feeds a typed
    /// native decoder. Keep its complete result across every suspension;
    /// model-facing presentation is bounded by the frontend afterward.
    pub fn run_protocol_entry_borrowed(
        &mut self,
        entry: &RootCustody,
        argument: i64,
        realm: RealmId,
        run_table: Option<&DataConTable>,
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
    ) -> Result<ResidentOutcome, ResidentError> {
        self.run_rooted_entry_observed(
            entry,
            argument,
            realm,
            run_table,
            ResultObservation::Protocol,
            settlement,
        )
    }

    fn run_rooted_entry_observed(
        &mut self,
        entry: &RootCustody,
        argument: i64,
        realm: RealmId,
        run_table: Option<&DataConTable>,
        observation: ResultObservation,
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
    ) -> Result<ResidentOutcome, ResidentError> {
        self.settle_dropped_custody();
        if entry.child_borrow.is_some() {
            return Err(ResidentError::UnauthenticatedChildCallback);
        }
        if !Arc::ptr_eq(&entry.cleanup.0, &self.custody_cleanup) {
            return Err(ResidentError::ForeignCustody);
        }
        let provenance = Arc::clone(&entry.provenance);
        let Some(entry) = entry.handle else {
            unreachable!("live custody contains its handle");
        };

        self.run_rooted_entry_prepared(
            entry,
            argument,
            realm,
            run_table,
            provenance,
            observation,
            HoleCheckedAuthority::None,
            self.run_context.lexical_scope,
            settlement,
        )
    }

    /// Apply one rooted Haskell function to one rooted Haskell argument and
    /// run the resulting `Eff` computation as a suspension-capable top-level
    /// turn. Both values remain opaque: no bridge, serialization, constructor
    /// inspection, or type-directed Rust code sits on this path.
    ///
    /// This is the value-to-code counterpart of [`Self::run_rooted_entry`]. It
    /// exists for boundaries such as actor mailboxes where both the handler
    /// and its protocol-indexed request are live Haskell values. The caller
    /// retains both roots across success or failure. A suspended computation
    /// owns its reachable values independently of these borrowed roots.
    pub fn run_rooted_application(
        &mut self,
        _name_hint: &str,
        function: &RootCustody,
        argument: &RootCustody,
        realm: RealmId,
        run_table: Option<&DataConTable>,
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
    ) -> Result<ResidentOutcome, ResidentError> {
        self.settle_dropped_custody();
        let function_handle = function.checked_handle(&self.custody_cleanup)?;
        let argument_handle = argument.checked_handle(&self.custody_cleanup)?;

        let mut provenance = (*function.provenance).clone();
        provenance.merge(&argument.provenance)?;
        self.run_rooted_application_prepared(
            function_handle,
            argument_handle,
            realm,
            run_table,
            Arc::new(provenance),
            settlement,
        )
    }

    /// A bounded, non-forcing text preview of a retained value's shape:
    /// constructor names (through this session's own constructor table) and
    /// literal fields, walked through [`PreparedEngine::inspect_retained`].
    /// No Haskell compiles and no thunk forces -- a still-unevaluated field
    /// or a callable (function/PAP) shape prints as `…` rather than being
    /// entered. `custody` is only borrowed; it remains usable afterward.
    ///
    /// `None` when there is no live machine to read from, `custody` belongs
    /// to a different session, or the root itself cannot be inspected (for
    /// example a bare function value with no constructor layer at all).
    #[must_use]
    pub fn render_retained_preview(
        &mut self,
        custody: &RootCustody,
        byte_budget: usize,
    ) -> Option<String> {
        if !Arc::ptr_eq(&custody.cleanup.0, &self.custody_cleanup) {
            return None;
        }
        let handle = custody.handle?;
        let table = self.state.session_table().clone();
        let engine = self.state.prepared_mut()?;
        // The walk itself runs against a generous internal cap (bounded work
        // regardless of `byte_budget`), then the caller's exact budget is
        // enforced once, at a line boundary, below -- cutting mid-walk would
        // land wherever a field happened to end, not at a readable line.
        let mut walk_budget = byte_budget.saturating_mul(4).max(4096);
        let mut out = String::new();
        render_retained_layer(engine, &table, handle, 0, &mut walk_budget, &mut out);
        Some(truncate_preview_at_line(out, byte_budget))
    }

    /// The prepared-route arm of [`Self::run_rooted_entry_borrowed`]: apply
    /// the rooted closure through the shared `__applyEntry` scaffold root
    /// (`settle_rooted_entry`), then finish through
    /// [`Self::finish_rooted_prepared`] exactly as an ordinary prepared turn
    /// finishes: a suspension parks under `realm` in the machine's ordinary
    /// continuation registry and resumes through [`Self::reenter_prepared`]
    /// like any other prepared frame, whatever produced it.
    fn run_rooted_entry_prepared(
        &mut self,
        entry: ValueHandle,
        argument: i64,
        realm: RealmId,
        run_table: Option<&DataConTable>,
        provenance: Arc<ProgramProvenance>,
        observation: ResultObservation,
        checked: HoleCheckedAuthority,
        lexical_scope: ScopeId,
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
    ) -> Result<ResidentOutcome, ResidentError> {
        let table = run_table
            .cloned()
            .unwrap_or_else(|| self.state.session_table().clone());
        let park = ParkPolicy {
            principal: self.run_context.principal,
            effect_policy: self.state.effect_policy(),
            live_payload: self.state.live_payload_policy(),
        };
        let ran = self.on_eval_thread(move |engine, _table, handlers, captured| {
            Ok(settle_rooted_entry(
                engine,
                entry,
                argument,
                realm,
                observation,
                park,
                &table,
                handlers,
                captured,
            ))
        })?;
        let (program, run) = ran?;
        self.complete_prepared(
            run,
            PreparedTurnMode::Value(observation),
            program,
            lexical_scope,
            provenance,
            None,
            checked,
            settlement,
        )
    }

    /// [`Self::run_rooted_entry_prepared`], but applying one rooted value to
    /// another through `__applyValue` (`settle_rooted_application`) — the
    /// prepared-route arm of [`Self::run_rooted_application`].
    fn run_rooted_application_prepared(
        &mut self,
        function: ValueHandle,
        argument: ValueHandle,
        realm: RealmId,
        run_table: Option<&DataConTable>,
        provenance: Arc<ProgramProvenance>,
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
    ) -> Result<ResidentOutcome, ResidentError> {
        let table = run_table
            .cloned()
            .unwrap_or_else(|| self.state.session_table().clone());
        let park = ParkPolicy {
            principal: self.run_context.principal,
            effect_policy: self.state.effect_policy(),
            live_payload: self.state.live_payload_policy(),
        };
        let ran = self.on_eval_thread(move |engine, _table, handlers, captured| {
            Ok(settle_rooted_application(
                engine, function, argument, realm, park, &table, handlers, captured,
            ))
        })?;
        let (program, run) = ran?;
        self.finish_rooted_prepared(
            run,
            program,
            provenance,
            ResultObservation::Presentation,
            settlement,
        )
    }

    /// Finish a rooted apply's settled layer through the same
    /// [`Self::complete_prepared`] a turn's own settled scaffold finishes
    /// through, in [`PreparedTurnMode::Value`]: a `Done` value is observed
    /// and returned (never bound into the persistent binding store — a rooted apply is
    /// not a session turn), and a `Suspended` frame is classified exactly
    /// like any other prepared suspension. `program` is the rooted apply's
    /// hosting program, carried only for `complete_prepared`'s own
    /// diagnostics — the parked frame's own evidence (not `program`) is what
    /// a later resume actually re-enters through.
    fn finish_rooted_prepared(
        &mut self,
        run: PreparedRun,
        program: ProgramId,
        provenance: Arc<ProgramProvenance>,
        observation: ResultObservation,
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
    ) -> Result<ResidentOutcome, ResidentError> {
        let lexical_scope = self.run_context.lexical_scope;
        self.complete_prepared(
            run,
            PreparedTurnMode::Value(observation),
            program,
            lexical_scope,
            provenance,
            None,
            HoleCheckedAuthority::None,
            settlement,
        )
    }

    /// Resume the suspended turn `hole` answered with `answer`, driving the
    /// fragment to its next suspension or completion. Atomic
    /// validate-before-consume: `hole`'s id must match the pending
    /// continuation or the pending one is untouched
    /// ([`ResidentError::WrongContinuation`], mirroring `engine.rs`:684–698 and
    /// the repl server's three-way resume errors).
    ///
    /// The ONE consuming entry point — replaces the old `resume`/`resume_bind`
    /// split. `hole` carries its own completion obligation ([`ResidentHole`]'s
    /// doc): a [`ResidentHole::Binding`] materializes its binder into the
    /// persistent binding store on completion, using the SAME binder/generation its
    /// initiating [`Self::run_bind`] carried; a [`ResidentHole::Plain`] does
    /// nothing extra. There is no external "is this pending a bind" flag left
    /// for a caller to get out of sync with which method it calls — there is
    /// only this one method, and the hole itself says what it owes.
    pub fn resume<T>(
        &mut self,
        hole: ResidentHole,
        answer: T,
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
    ) -> Result<ResidentOutcome, ResidentError>
    where
        T: tidepool_bridge::ToHaskell + Send + 'static,
    {
        self.resume_classified(hole, answer, settlement)
            .map_err(ResidentResumeError::into_inner)
    }

    /// Select the checked return belonging to this exact parked requester before
    /// fencing its source. An authenticated unchecked entry has no checked return;
    /// a stale checked child cannot select a later active item.
    pub fn capture_checked_return_owner(
        &self,
        private: &Arc<super::PrivateExecutionAdmission>,
        hole: &ResidentHole,
    ) -> Result<Option<super::RuntimeCheckedReturnOwner>, ResidentError> {
        let entry = self
            .parked
            .iter()
            .find(|entry| entry.name == hole.cont_id())
            .ok_or_else(|| ResidentError::WrongContinuation {
                attempted: hole.cont_id().to_owned(),
                pending: self.parked.iter().map(|entry| entry.name.clone()).collect(),
            })?;
        if self.parked_realm(hole).is_none() {
            return Err(SessionError::from(super::SessionTransitionReason::WrongPhase).into());
        }
        let borrow = match &entry.seed.checked {
            HoleCheckedAuthority::Root(root) => {
                let borrow = root.child_borrow(ChildBorrowKind::SynchronousScope);
                borrow.validate(&self.state)?;
                borrow
            }
            HoleCheckedAuthority::BorrowedChild(child) => {
                self.validate_child_callback(child)?;
                match child.checked.clone() {
                    Some(borrow) => borrow,
                    None => {
                        private.validate_unchecked_return(&self.state, entry.seed.lexical_scope)?;
                        return Ok(None);
                    }
                }
            }
            HoleCheckedAuthority::None => {
                private.validate_unchecked_return(&self.state, entry.seed.lexical_scope)?;
                return Ok(None);
            }
        };
        let selected = private.capture_checked_return_owner(&self.state)?;
        if !selected.matches_borrow(&borrow) {
            return Err(SessionError::from(super::SessionTransitionReason::OwnerChanged).into());
        }
        Ok(Some(selected))
    }

    /// [`Self::resume`] with authoritative pre-consume versus post-consume
    /// failure classification for callers that publish effect disposition.
    pub fn resume_classified<T>(
        &mut self,
        hole: ResidentHole,
        answer: T,
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
    ) -> Result<ResidentOutcome, ResidentResumeError>
    where
        T: tidepool_bridge::ToHaskell + Send + 'static,
    {
        self.resume_response_classified(hole, Response::new(answer), settlement)
    }

    /// Resume a suspended turn from one owned structural source. Conversion
    /// errors are classified at the validate-before-consume boundary, while
    /// the parked continuation is still available to retry or abort.
    pub fn resume_response(
        &mut self,
        hole: ResidentHole,
        answer: Response,
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
    ) -> Result<ResidentOutcome, ResidentError> {
        self.resume_response_classified(hole, answer, settlement)
            .map_err(ResidentResumeError::into_inner)
    }

    /// [`Self::resume_response`] retaining whether the original continuation
    /// was consumed. The resident registry is the sole authority for this
    /// distinction; callers must not infer it from error text or variants.
    pub fn resume_response_classified(
        &mut self,
        hole: ResidentHole,
        answer: Response,
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
    ) -> Result<ResidentOutcome, ResidentResumeError> {
        let id = match hole {
            ResidentHole::Plain(h) => h.id,
            ResidentHole::Binding(h) => h.id,
            ResidentHole::ProjectedBinding(h) => h.id,
        };
        self.reenter(&id, ResidentResumeInput::Response(answer), None, settlement)
    }

    /// Abort the suspended turn without entering its continuation. Validate the
    /// exact parked entry before consuming it. Success confirms native frame
    /// abortion and that reconciliation/reaping ran; resource cleanup obligations
    /// remain with their owners. Refusals and native failures retain their errors.

    pub fn abort_continuation(&mut self, cont_id: &str) -> Result<(), ResidentError> {
        let Some(entry) = self.parked.iter().find(|entry| entry.name == cont_id) else {
            return Err(ResidentError::WrongContinuation {
                attempted: cont_id.to_string(),
                pending: self.parked.iter().map(|entry| entry.name.clone()).collect(),
            });
        };
        let frame_id = entry.id;
        let aborted = self.on_eval_thread(move |engine, _table, _handlers, _captured| {
            Ok(engine.abort_parked(frame_id))
        });
        self.reconcile_failed_reentry(cont_id, frame_id);
        // Reconciliation can drop the frame's final resource owner after
        // the eval entry's drain. Reap that queued custody before returning.
        self.settle_dropped_custody();
        aborted??;
        Ok(())
    }

    /// Settle the exact frame whose terminal effect its interpreter accepted.
    /// Acceptance belongs to that interpreter; this owner authenticates the
    /// private execution, native frame, checked root and actual prefix. Ordinary
    /// cancellation still uses `abort_continuation` and cannot publish a prefix.
    pub fn settle_terminal_transfer(
        &mut self,
        private: Option<&Arc<super::PrivateExecutionAdmission>>,
        hole: ResidentHole,
        realm: RealmId,
    ) -> Result<TerminalTransferCompletion, ResidentError> {
        self.settle_dropped_custody();
        let entry = self
            .parked
            .iter()
            .find(|entry| entry.name == hole.cont_id())
            .ok_or_else(|| ResidentError::WrongContinuation {
                attempted: hole.cont_id().to_owned(),
                pending: self.parked.iter().map(|entry| entry.name.clone()).collect(),
            })?;
        if self.run_context.resource_scope != realm
            || self.state.parked_realm(entry.id) != Some(realm)
            || entry.seed.lexical_scope != self.run_context.lexical_scope
        {
            return Err(SessionError::from(super::SessionTransitionReason::OwnerChanged).into());
        }
        let checked = match &entry.seed.checked {
            HoleCheckedAuthority::Root(root) => Some(root.clone()),
            HoleCheckedAuthority::None => None,
            HoleCheckedAuthority::BorrowedChild(_) => {
                return Err(
                    SessionError::from(super::SessionTransitionReason::OwnerChanged).into(),
                );
            }
        };
        let frame_id = entry.id;
        let prepared = match (&checked, private) {
            (Some(checked), Some(private)) => {
                Some(checked.prepare_terminal_prefix(&self.state, private)?)
            }
            (Some(_), None) => {
                return Err(
                    SessionError::from(super::SessionTransitionReason::OwnerChanged).into(),
                );
            }
            (None, Some(private)) => {
                private.validate_unchecked_return(&self.state, entry.seed.lexical_scope)?;
                None
            }
            (None, None) => None,
        };
        let observed = checked.as_ref().map(|checked| checked.terminal_position());
        let aborted = self.on_eval_thread(move |engine, _table, _handlers, _captured| {
            Ok(engine.abort_parked(frame_id))
        });
        if let Err(error) = aborted.and_then(|outcome| outcome.map_err(ResidentError::from)) {
            self.reconcile_failed_reentry(hole.cont_id(), frame_id);
            self.settle_dropped_custody();
            return Err(error);
        }
        #[cfg(test)]
        if let Some(observer) = self.terminal_retirement_observer.take() {
            observer();
        }
        let completed = match (checked.as_ref(), private, prepared) {
            (Some(checked), Some(private), Some(prepared)) => {
                checked.commit_terminal_prefix(&self.state, private, prepared)
            }
            (None, Some(private), None) => {
                private.validate_unchecked_return(&self.state, self.run_context.lexical_scope)
            }
            (None, None, None) => Ok(()),
            _ => unreachable!("terminal preparation retains its exact checked owner"),
        };
        if completed.is_err() {
            if let Some(checked) = &checked {
                checked.fail();
            }
        }
        // This is terminal retirement, not failed re-entry. The ready frontier
        // is installed only after native abortion; an intervening fence instead
        // leaves the checked owner failed while preserving the accepted effect.
        self.retire_resumed(Some(hole.cont_id()));
        self.settle_dropped_custody();
        completed?;
        Ok(match observed {
            Some((terminal_item, unrun_suffix)) => TerminalTransferCompletion::CheckedPrefix {
                terminal_item,
                unrun_suffix,
            },
            None => TerminalTransferCompletion::Unchecked,
        })
    }

    fn reenter(
        &mut self,
        cont_id: &str,
        input: ResidentResumeInput,
        additional_provenance: Option<&ProgramProvenance>,
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
    ) -> Result<ResidentOutcome, ResidentResumeError> {
        self.reenter_with_observation(
            cont_id,
            input,
            ResumeObservation::Original,
            additional_provenance,
            settlement,
        )
    }

    fn reenter_with_observation(
        &mut self,
        cont_id: &str,
        input: ResidentResumeInput,
        observation: ResumeObservation,
        additional_provenance: Option<&ProgramProvenance>,
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
    ) -> Result<ResidentOutcome, ResidentResumeError> {
        // Validate BEFORE consuming: `cont_id` must be a MEMBER of the parked
        // set (any-order resume — the machine imposes no order and neither do
        // we). A mismatch leaves every parked frame intact.
        let Some(entry) = self.parked.iter().find(|entry| entry.name == cont_id) else {
            return Err(ResidentResumeError::Rejected(
                ResidentError::WrongContinuation {
                    attempted: cont_id.to_string(),
                    pending: self.parked.iter().map(|entry| entry.name.clone()).collect(),
                },
            ));
        };
        let frame_id = entry.id;
        let mut seed = entry.seed.clone();
        if !self.state.scope_tree().is_live(seed.lexical_scope) {
            return Err(ResidentResumeError::Rejected(
                SessionError::from(super::SessionTransitionReason::ScopeRevoked).into(),
            ));
        }
        if let ResumeObservation::ToolPresentation = observation {
            match &mut seed.obligation {
                HoleObligation::Plain(original)
                    if matches!(original, ResultObservation::Protocol) =>
                {
                    *original = ResultObservation::Presentation;
                }
                _ => {
                    return Err(ResidentResumeError::Rejected(
                        ResidentError::InvalidPresentationContinuation,
                    ));
                }
            }
        }
        let mut provenance = Arc::clone(&entry.provenance);
        if let Some(additional) = additional_provenance {
            Arc::make_mut(&mut provenance)
                .merge(additional)
                .map_err(ResidentError::from)
                .map_err(ResidentResumeError::Rejected)?;
        }
        // The machine is authoritative on whether the frame was actually
        // consumed: `resume_continuation` NF-forces a data-kinded answer BEFORE
        // removing the frame (A5), and on a retryable rejection leaves it
        // parked and rooted — this hole must NOT be cleared here, or a
        // retryable failure wedges the session. `classify_parked` (on `Ok`)
        // is the sole owner of the parked set on a real outcome. The frame
        // replays its own kind/table/tag, so bind-vs-plain needs no
        // re-declaration here (`bind` is only used for materialization
        // below). Completion handles likewise belong to the frame's retained
        // realm, which must be captured before resume consumes that frame.
        let checked = seed.checked.clone();
        if let HoleCheckedAuthority::BorrowedChild(child) = &checked {
            self.validate_child_callback(child)
                .map_err(ResidentResumeError::Rejected)?;
        }
        if let Some(checked) = checked.root() {
            checked
                .begin_reentry(&self.state, seed.lexical_scope)
                .map_err(ResidentError::from)
                .map_err(ResidentResumeError::Rejected)?;
        }
        let running = checked
            .root()
            .map(|completion| RunningCheckedTicket::new(Arc::clone(completion)));
        let resumed = self
            .reenter_prepared(cont_id, frame_id, input, seed, provenance, settlement)
            .map_err(|error| {
                if self.state.parked_ids().contains(&frame_id) {
                    if let Some(checked) = checked.root() {
                        checked.rejected_reentry();
                    }
                    ResidentResumeError::Rejected(error)
                } else {
                    if let Some(checked) = checked.root() {
                        checked.fail();
                    }
                    ResidentResumeError::Consumed(error)
                }
            });
        if matches!(&resumed, Ok(_) | Err(ResidentResumeError::Rejected(_))) {
            if let Some(ticket) = running {
                ticket.handoff();
            }
        }
        resumed
    }

    /// Move the machine onto a stack-sized eval thread, run `body`, and move the
    /// machine back. The threadless mechanism's `run_fragment`/`resume`
    /// re-install the machine's per-thread
    /// reach and re-point GC state at the retained heap. Only the machine (and
    /// the accumulated table) crosses to the thread; the rest of the session
    /// core is `!Send` (raw-pointer roots) and stays here.
    ///
    /// The machine is taken via [`PersistentSession::lease_machine`], whose
    /// [`super::MachineLease`] restores it into `self.state` on EVERY exit from
    /// this function — success, an effect error, a caught panic, or a failed
    /// thread spawn (a transient OS resource failure, not a bug) — so no path
    /// can leave the session permanently machineless.
    fn on_eval_thread<F, T>(&mut self, body: F) -> Result<T, ResidentError>
    where
        T: Send,
        F: FnOnce(
                &mut super::prepared::PreparedEngine,
                &DataConTable,
                &mut H,
                &O,
            ) -> Result<T, EffectError>
            + Send,
    {
        self.on_eval_thread_with_stack(EVAL_STACK_SIZE, body)
    }

    /// [`Self::on_eval_thread`], with the eval thread's stack size as a
    /// parameter rather than the hardcoded [`EVAL_STACK_SIZE`] — split out
    /// so a test can force `spawn_scoped` to fail deterministically (an
    /// absurd stack size) without changing production eval-thread semantics,
    /// which always go through [`Self::on_eval_thread`]'s fixed constant.
    fn on_eval_thread_with_stack<F, T>(
        &mut self,
        stack_size: usize,
        body: F,
    ) -> Result<T, ResidentError>
    where
        T: Send,
        F: FnOnce(
                &mut super::prepared::PreparedEngine,
                &DataConTable,
                &mut H,
                &O,
            ) -> Result<T, EffectError>
            + Send,
    {
        self.settle_dropped_custody();
        let mut lease = self.state.lease_machine();
        let (machine_ref, table) = lease.parts();
        let handlers = &mut self.handlers;
        // The sink is Arc-backed (`OutputSink: Clone + Send`) and shares its
        // buffer; move a clone onto the thread rather than requiring `O: Sync`
        // for a borrow — matches the oneshot engine's `captured.clone()`.
        let captured = self.captured.clone();

        // A scoped thread borrows `machine_ref`/`handlers`/`table`/`captured`
        // from this frame. `EVAL_STACK_SIZE` matches the oneshot eval thread
        // (deep JIT recursion needs it), so `Builder::spawn_scoped` (the
        // stack-sized form of `scope.spawn`) is used. Unlike the oneshot form,
        // a failed spawn here is reported through `outcome`, not `.expect()` —
        // `guard` is still alive and restores the machine either way.
        let outcome = std::thread::scope(|scope| {
            match std::thread::Builder::new()
                .name("tidepool-resident-eval".into())
                .stack_size(stack_size)
                .spawn_scoped(scope, || {
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        body(machine_ref, table, handlers, &captured)
                    }))
                }) {
                Ok(handle) => match handle.join() {
                    Ok(Ok(body_result)) => EvalThreadOutcome::Ran(body_result),
                    Ok(Err(panic)) => EvalThreadOutcome::Panicked(panic),
                    Err(join_panic) => EvalThreadOutcome::Panicked(join_panic),
                },
                Err(spawn_err) => EvalThreadOutcome::SpawnFailed(spawn_err),
            }
        });

        // `lease` drops here (function-end, on every path above), restoring
        // the machine into `self.state` regardless of how `outcome` resolved.
        match outcome {
            EvalThreadOutcome::Ran(Ok(t)) => Ok(t),
            EvalThreadOutcome::Ran(Err(e)) => Err(ResidentError::Run(RuntimeError::Jit(e))),
            EvalThreadOutcome::Panicked(payload) => Err(panic_to_run_error(payload)),
            EvalThreadOutcome::SpawnFailed(e) => Err(ResidentError::EvalThread(e)),
        }
    }

    /// Release affine roots whose handles were dropped while the machine was
    /// checked into a registry or otherwise unavailable to the token itself.
    fn settle_dropped_custody(&mut self) -> usize {
        // Take the complete batch before entering exact retirement, which may
        // itself settle other dropped custody. Refusal preserves each receipt.
        let private_hosts = std::mem::take(&mut *self.custody_cleanup.private_host_bindings.lock());
        let mut private_host_count = 0;
        let mut unresolved = Vec::new();
        for retained in private_hosts {
            let retirement = match retained.write.private_mount_owner() {
                Some((execution, binder))
                    if self.state.scope_tree().is_live(execution.private_scope()) =>
                {
                    self.retire_private_host_binding_owner(execution, binder, &retained.write)
                }
                Some((execution, _)) => retained
                    .write
                    .settle_retired_scope(&self.state, execution)
                    .map_err(ResidentError::Session),
                None => Err(SessionError::StaleStagedDeclaration.into()),
            };
            match retirement {
                Ok(()) => private_host_count += 1,
                Err(_) => unresolved.push(retained),
            }
        }
        self.custody_cleanup
            .private_host_bindings
            .lock()
            .extend(unresolved);
        let bindings_before = self.state.bindings().mutation_revision();
        self.state.reap_admission_leases();
        let startup_entries = std::mem::take(&mut *self.custody_cleanup.startup_entries.lock());
        let startup_count = startup_entries.len();
        for entry in startup_entries {
            if let Some(engine) = self.state.prepared_mut() {
                engine.unpin(entry.program);
            }
            if self.state.scope_tree().is_live(entry.scope) {
                let changed = self
                    .state
                    .retire_failed_turn_source_instances(entry.scope, &entry.source_keys);
                if changed {
                    self.advance_public_visibility(entry.scope);
                }
            }
        }
        let leases = std::mem::take(&mut *self.custody_cleanup.binding_leases.lock());
        let mut released = Vec::new();
        for retained in leases {
            released.extend(self.state.release_binding_leases(retained));
        }
        released.extend(self.state.collect_binding_observations());
        let changed_scopes: HashSet<_> = released.iter().map(|entry| entry.scope).collect();
        let binding_count = self.state.release_binding_roots(released);
        for scope in changed_scopes {
            self.advance_public_visibility(scope);
        }
        // Last leases can remove entries after their scopes were retired.
        // Exhausted revision witnesses require pruning on every owner entry.
        if bindings_before.is_none() || self.state.bindings().mutation_revision() != bindings_before
        {
            self.prune_binding_metadata();
        }
        let handles = self.custody_cleanup.take_all();
        let count = handles.len();
        if let Some(engine) = self.state.prepared_mut() {
            for handle in handles {
                engine.discard_handle(handle);
            }
        }
        count + binding_count + startup_count + private_host_count
    }

    /// Install the signal an owning lifecycle manager uses to resume cleanup
    /// after a root is dropped while this session is checked in. The callback
    /// is invoked after cleanup has been queued and the external lease count
    /// released, with no session or cleanup lock held.
    pub fn set_custody_cleanup_notifier(&mut self, notify: Arc<dyn Fn() + Send + Sync>) {
        self.custody_cleanup.set_notifier(notify);
    }

    /// Observe counted external work without executing queued cleanup.
    pub fn external_custody_count(&self) -> usize {
        self.custody_cleanup.external_leases.load(Ordering::Acquire)
    }

    /// Drain released custody and observe external leases plus private-host
    /// cleanup refusals. This does not establish final session-removal eligibility.
    pub fn outstanding_custody(&mut self) -> usize {
        self.settle_dropped_custody();
        self.external_custody_count() + self.custody_cleanup.private_host_bindings.lock().len()
    }

    /// A child can lose admission while its native advance runs. Dispose that
    /// advance's actual custody before reporting refusal; an unconfirmed frame
    /// stays in the existing resident registry for its invocation's cleanup.
    fn dispose_rejected_child_run(
        &mut self,
        run: PreparedRun,
        resumed: Option<&str>,
        seed: HoleSeed,
        provenance: Arc<ProgramProvenance>,
    ) -> Result<(), ResidentError> {
        let engine = self.state.require_prepared()?;
        let cleanup = match &run {
            PreparedRun::Done { handle, .. } => {
                engine.release(*handle);
                Ok(())
            }
            PreparedRun::Projected { fields } => {
                engine.release_all(fields.iter().copied());
                Ok(())
            }
            PreparedRun::Suspended { id, .. } | PreparedRun::Deferred { id, .. } => {
                engine.abort_parked(*id)
            }
        };
        if let Err(error) = cleanup {
            match run {
                PreparedRun::Suspended {
                    id,
                    request,
                    context,
                }
                | PreparedRun::Deferred {
                    id,
                    request,
                    context,
                    ..
                } => {
                    if self.state.parked_ids().contains(&id) {
                        self.classify_parked(
                            ParkedRun::Suspended {
                                id,
                                request,
                                context,
                            },
                            resumed,
                            seed,
                            provenance,
                        );
                    } else {
                        self.retire_resumed(resumed);
                    }
                }
                PreparedRun::Done { .. } | PreparedRun::Projected { .. } => {
                    unreachable!("value release is infallible")
                }
            }
            return Err(error.into());
        }
        self.retire_resumed(resumed);
        Ok(())
    }

    /// Classify a projected parked outcome into a [`ResidentOutcome`]:
    /// completion retires `resumed` (the hole this outcome answered — `None`
    /// for a fresh run, which retires nothing), suspension mints a hole of
    /// `seed`'s obligation and pushes `(id string, id)` onto the parked set.
    /// Output is drained on completion and snapshotted on suspension, same as
    /// the engine.
    fn classify_parked(
        &mut self,
        outcome: ParkedRun,
        resumed: Option<&str>,
        seed: HoleSeed,
        provenance: Arc<ProgramProvenance>,
    ) -> ResidentOutcome {
        let mut resource_owners = resumed
            .and_then(|name| self.parked.iter().find(|entry| entry.name == name))
            .map(|entry| entry.resource_owners.clone())
            .unwrap_or_default();
        for owner in &self.continuation_resource_owners {
            if !resource_owners
                .iter()
                .any(|retained| Arc::ptr_eq(retained, owner))
            {
                resource_owners.push(owner.clone());
            }
        }
        match outcome {
            ParkedRun::CompletedValue(Some(value)) => {
                self.retire_resumed(resumed);
                let output = self.captured.drain();
                ResidentOutcome::Completed {
                    output,
                    result: EvalResult::new(value, self.state.session_table().clone(), Vec::new()),
                }
            }
            ParkedRun::CompletedValue(None) => {
                self.retire_resumed(resumed);
                ResidentOutcome::CompletedWithoutResult {
                    output: self.captured.drain(),
                }
            }
            ParkedRun::Suspended {
                id,
                request,
                context,
            } => {
                // A resume that re-suspended: the OLD hole is spent (the
                // frame was consumed; a fresh frame parked under a FRESH id —
                // ids are never reused) and the new one replaces it.
                let cont_id = self.next_cont_id();
                let hole = ResidentHole::mint(cont_id.clone(), &seed);
                self.parked.push(ParkedContinuation {
                    name: cont_id.clone(),
                    id,
                    request_context: context,
                    provenance,
                    seed,
                    resource_owners,
                });
                self.retire_resumed(resumed);
                if let Some(observer) = &self.continuation_observer {
                    observer(ResidentContinuationEvent::Parked(cont_id.clone()));
                }
                let output = self.captured.snapshot();
                ResidentOutcome::Suspended {
                    output,
                    hole,
                    request,
                }
            }
            ParkedRun::Deferred {
                id,
                request,
                context,
                work,
            } => {
                let cont_id = self.next_cont_id();
                let hole = ResidentHole::mint(cont_id.clone(), &seed);
                self.parked.push(ParkedContinuation {
                    name: cont_id.clone(),
                    id,
                    request_context: context,
                    provenance,
                    seed,
                    resource_owners,
                });
                self.retire_resumed(resumed);
                if let Some(observer) = &self.continuation_observer {
                    observer(ResidentContinuationEvent::Parked(cont_id.clone()));
                }
                ResidentOutcome::Deferred {
                    output: self.captured.snapshot(),
                    hole,
                    request,
                    work,
                }
            }
        }
    }

    /// After a failed re-entry, reconcile the hole against the machine's
    /// ground truth BY IDENTITY: if the frame is gone from the registry, it
    /// WAS consumed before the failure (a genuine mid-run error, or an abort)
    /// and the hole is spent. If it is still parked, this was a retryable
    /// rejection by the prepared validator and the hole stays
    /// untouched. A boolean "is the machine suspended" cannot answer this
    /// with N frames parked; membership can.
    fn reconcile_failed_reentry(&mut self, cont_id: &str, frame_id: ContinuationId) {
        let still_parked = self.state.parked_ids().contains(&frame_id);
        if !still_parked {
            if let Some(checked) = self
                .parked
                .iter()
                .find(|entry| entry.name == cont_id)
                .and_then(|entry| entry.seed.checked.root())
            {
                checked.fail();
            }
            self.parked.retain(|entry| entry.name != cont_id);
            if let Some(observer) = &self.continuation_observer {
                observer(ResidentContinuationEvent::Retired(cont_id.to_owned()));
            }
        }
    }

    /// Resume the private named-tool result publication under the bounded
    /// presentation observation contract. The caller has retained semantics.
    pub fn resume_tool_presentation(
        &mut self,
        hole: ResidentHole,
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
    ) -> Result<ResidentOutcome, ResidentResumeError> {
        self.reenter_with_observation(
            hole.cont_id(),
            ResidentResumeInput::Response(Response::new(())),
            ResumeObservation::ToolPresentation,
            None,
            settlement,
        )
    }

    /// The prepared arm of [`Self::reenter`]. A host-built `Answer` is
    /// validated against the frame's site evidence and built before the frame
    /// is taken, then the runner's resume entry re-enters the continuation
    /// and the settled layer finishes through the same routine as the initial
    /// run ([`finish_prepared`], [`Self::complete_prepared`]); a refused
    /// answer leaves the frame parked and the hole open. `Abort` consumes the
    /// frame without entering it and fails the ask through the normal abort contract.
    /// Handle inputs borrow an already-retained value, directly or inside a
    /// constructor. Its owner retains the root throughout resumption.
    fn reenter_prepared(
        &mut self,
        cont_id: &str,
        frame_id: ContinuationId,
        input: ResidentResumeInput,
        seed: HoleSeed,
        provenance: Arc<ProgramProvenance>,
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
    ) -> Result<ResidentOutcome, ResidentError> {
        let HoleSeed {
            lexical_scope,
            obligation,
            checked,
        } = seed;
        // The actual parked owner's obligation determines completion; the
        // external hole supplies no binder, scope or checked authority.
        let mode = match &obligation {
            HoleObligation::Plain(observation) => PreparedTurnMode::Value(*observation),
            HoleObligation::Binding { binder, generation } => PreparedTurnMode::Binding {
                binder,
                generation: *generation,
            },
            HoleObligation::ProjectedBinding {
                binders,
                generation,
            } => PreparedTurnMode::Projected {
                binders,
                generation: *generation,
            },
        };
        let plan = settle_plan_of(&mode);
        let park = ParkPolicy {
            principal: self.run_context.principal,
            effect_policy: self.state.effect_policy(),
            live_payload: self.state.live_payload_policy(),
        };
        let resumed = self.on_eval_thread(move |engine, table, handlers, captured| {
            let outcome = match input {
                ResidentResumeInput::Response(response) => {
                    engine.resume_with_structural_answer(frame_id, &response, table)
                }
                ResidentResumeInput::Handle(handle) => engine.resume_with_handle(frame_id, handle),
                ResidentResumeInput::FramedHandle {
                    handle,
                    constructor,
                    prefix,
                } => engine.resume_with_framed_handle(frame_id, handle, constructor, prefix, table),
                ResidentResumeInput::NestedHandle {
                    handle,
                    constructors,
                } => engine.resume_with_nested_handle(frame_id, handle, &constructors),
                ResidentResumeInput::FramedHandleSources {
                    handle,
                    constructor,
                    prefix,
                } => engine.resume_with_framed_handle_sources(
                    frame_id,
                    handle,
                    constructor,
                    &prefix,
                    table,
                ),
            };
            Ok(outcome.and_then(|resumed| {
                let runner = resumed.runner;
                finish_prepared(
                    engine,
                    runner,
                    resumed.realm,
                    plan,
                    park,
                    table,
                    handlers,
                    captured,
                    resumed.settlement,
                )
                .map(|run| (runner, run))
            }))
        });
        let (runner, run) = match resumed {
            Ok(Ok(resumed)) => resumed,
            Ok(Err(error)) => {
                self.reconcile_failed_reentry(cont_id, frame_id);
                return Err(error.into());
            }
            Err(error) => {
                self.reconcile_failed_reentry(cont_id, frame_id);
                return Err(error);
            }
        };
        self.complete_prepared(
            run,
            mode,
            runner,
            lexical_scope,
            provenance,
            Some(cont_id),
            checked,
            settlement,
        )
    }

    /// Retain independent custody of the current root-scope binding.
    pub fn retain_binding_custody(
        &mut self,
        name: &str,
    ) -> Result<Option<RootCustody>, ResidentError> {
        let Some(entry) = self.state.bindings().resolve(name) else {
            return Ok(None);
        };
        self.retain_binding_custody_in(ScopeId::ROOT, name, entry.id)
    }

    /// Retain the exact binding visible from `scope`. The new handle owns a
    /// separate root of the same object and survives retirement of the binding.
    pub fn retain_binding_custody_in(
        &mut self,
        scope: ScopeId,
        name: &str,
        expected: SessionVarId,
    ) -> Result<Option<RootCustody>, ResidentError> {
        let Some((handle, provenance)) = self.exact_binding_source(scope, name, expected)? else {
            return Ok(None);
        };
        let engine = self
            .state
            .prepared_mut()
            .ok_or(PreparedRuntimeError::SourceScopeAdmission)?;
        let prepared = engine
            .prepared_handle_of(handle)
            .ok_or(PreparedRuntimeError::SourceScopeAdmission)?;
        let retained = engine.retain_handle_value(prepared, RealmId::ROOT)?;
        Ok(Some(RootCustody::new(
            retained.raw(),
            Arc::clone(&self.custody_cleanup),
            provenance,
        )))
    }

    fn exact_binding_source(
        &self,
        scope: ScopeId,
        name: &str,
        expected: SessionVarId,
    ) -> Result<Option<(ValueHandle, Arc<ProgramProvenance>)>, ResidentError> {
        if !self.state.scope_tree().is_live(scope) {
            return Err(SessionError::DeadScope(scope).into());
        }
        let Some(entry) = self
            .state
            .resolve_in(scope, name)
            .filter(|entry| entry.id == expected)
        else {
            return Ok(None);
        };
        let reachable = self
            .state
            .bindings()
            .scope_reachable_binding_ids(self.state.scope_tree(), self.run_context.lexical_scope);
        if !reachable.contains(&expected) {
            return Err(PreparedRuntimeError::SourceScopeAdmission.into());
        }
        Ok(Some((
            entry.value.handle.raw(),
            self.state
                .binding_provenance(expected.raw())
                .cloned()
                .unwrap_or_default(),
        )))
    }

    /// Resolve and borrow an exact mounted binding while delivering one framed
    /// response. Missing or shadowed input leaves the parked hole untouched.
    pub fn resume_framed_binding_sources_classified<T>(
        &mut self,
        hole: &ResidentHole,
        scope: ScopeId,
        name: &str,
        expected: SessionVarId,
        constructor: tidepool_repr::DataConId,
        prefix: Vec<T>,
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
    ) -> Result<Option<ResidentOutcome>, ResidentResumeError>
    where
        T: tidepool_bridge::ToHaskell + Send + 'static,
    {
        let Some((handle, provenance)) = self
            .exact_binding_source(scope, name, expected)
            .map_err(ResidentResumeError::Rejected)?
        else {
            return Ok(None);
        };
        let cont_id = match hole {
            ResidentHole::Plain(hole) => &hole.id,
            ResidentHole::Binding(hole) => &hole.id,
            ResidentHole::ProjectedBinding(hole) => &hole.id,
        };
        self.reenter(
            cont_id,
            ResidentResumeInput::FramedHandleSources {
                handle,
                constructor,
                prefix: prefix
                    .into_iter()
                    .map(|field| Box::new(field) as Box<dyn tidepool_bridge::ToHaskell + Send>)
                    .collect(),
            },
            Some(&provenance),
            settlement,
        )
        .map(Some)
    }

    fn retire_resumed(&mut self, resumed: Option<&str>) {
        let Some(hole) = resumed else {
            return;
        };
        self.parked.retain(|entry| entry.name != hole);
        if let Some(observer) = &self.continuation_observer {
            observer(ResidentContinuationEvent::Retired(hole.to_owned()));
        }
    }
}

#[cfg(test)]
mod custody_release_tests {
    use super::*;

    #[derive(Clone)]
    struct EmptyOutput;
    impl OutputSink for EmptyOutput {
        fn drain(&self) -> Vec<String> {
            Vec::new()
        }
        fn snapshot(&self) -> Vec<String> {
            Vec::new()
        }
    }
    type TestSession = ResidentSession<frunk::HNil, EmptyOutput>;

    #[test]
    fn projected_capture_refuses_missing_and_extra_fields_before_binding() {
        for fields_count in [0, 2] {
            let mut resident = TestSession::unbootstrapped(frunk::HNil, EmptyOutput, 1024, None);
            let entries = (0..fields_count.max(1))
                .map(|index| {
                    crate::session::prepared::tests::evaluated_publication_fixture(
                        &mut resident.state,
                        "projected",
                        801 + index as u64,
                    )
                })
                .collect::<Vec<_>>();
            let binder = BoundBinder {
                name: entries[0].name.0.clone(),
                var_id: entries[0].id.raw(),
                module: entries[0].module.module_name(),
                tier: ValueTier::ForceData,
                type_display: "Int".into(),
                root_head: None,
                host_authority: None,
            };
            let handles = entries
                .iter()
                .map(|entry| entry.value.handle)
                .collect::<Vec<_>>();
            let engine = resident.state.prepared_mut().unwrap();
            let program = engine.hosting_program(handles[0]).unwrap();
            if fields_count == 0 {
                engine.release(handles[0]);
            }
            let outcome = tidepool_testing::with_settlement(|settlement| {
                resident.complete_prepared(
                    PreparedRun::Projected {
                        fields: handles.iter().copied().take(fields_count).collect(),
                    },
                    PreparedTurnMode::Projected {
                        binders: std::slice::from_ref(&binder),
                        generation: Generation(801),
                    },
                    program,
                    ScopeId::ROOT,
                    Arc::default(),
                    None,
                    HoleCheckedAuthority::None,
                    settlement,
                )
            });
            assert!(matches!(
                outcome,
                Err(ResidentError::Prepared(PreparedRuntimeError::ProjectionShape {
                    binders: 1,
                    fields,
                })) if fields == fields_count
            ));
            assert!(resident.state.bindings().get(entries[0].id).is_none());
            assert!(resident.state.binding_provenance(binder.var_id).is_none());
            for handle in handles {
                assert!(resident
                    .state
                    .prepared()
                    .unwrap()
                    .prepared_handle_of(handle.raw())
                    .is_none());
            }
        }
    }

    #[test]
    fn final_external_lease_is_released_before_its_cleanup_notification() {
        for mode in 0..5 {
            let mut session = TestSession::unbootstrapped(frunk::HNil, EmptyOutput, 1024, None);
            let cleanup = Arc::clone(&session.custody_cleanup);
            let lexical = session.mint_isolated_scope_with_lease().unwrap();
            let source = lexical.original_source().clone();
            let released_source = Arc::downgrade(&source);
            let mut provenance = ProgramProvenance::default();
            provenance
                .original_sources
                .replace_origin(17, RuntimeSourceOrigin::Known(source));
            let provenance = Arc::new(provenance);
            drop(lexical);
            session.state.reap_admission_leases();
            let action: Box<dyn FnOnce() + Send> = match mode {
                0 => {
                    let token = RootCustody::new(ValueHandle(1), cleanup.clone(), provenance);
                    Box::new(move || drop(token))
                }
                1..=2 => {
                    let token = RootCustody::new(ValueHandle(1), cleanup.clone(), provenance);
                    let transfer = token.into_transfer();
                    if mode == 2 {
                        Box::new(move || transfer.commit())
                    } else {
                        Box::new(move || drop(transfer))
                    }
                }
                3 => {
                    drop(provenance);
                    let token = session.lease_bindings(&[]);
                    Box::new(move || drop(token))
                }
                _ => {
                    let token = RootCustody::new(ValueHandle(1), cleanup.clone(), provenance);
                    let token = token.into_transfer().into_custody();
                    Box::new(move || drop(token))
                }
            };
            drop(cleanup);
            assert_eq!(session.outstanding_custody(), 1);
            assert_eq!(released_source.strong_count(), usize::from(mode != 3));
            let (notification, observing) = std::sync::mpsc::sync_channel(0);
            let (checked, after_check) = std::sync::mpsc::sync_channel(0);
            let after_check = Mutex::new(after_check);
            session.set_custody_cleanup_notifier(Arc::new(move || {
                notification.send(()).unwrap();
                after_check
                    .lock()
                    .recv_timeout(std::time::Duration::from_secs(2))
                    .unwrap();
            }));
            let dropping = std::thread::spawn(action);
            // Force cleanup's observer to run while the releasing token's
            // destructor is blocked inside its notification callback.
            observing
                .recv_timeout(std::time::Duration::from_secs(2))
                .unwrap();
            let outstanding = session.outstanding_custody();
            let source_released = released_source.upgrade().is_none();
            let queued_roots = session.custody_cleanup.abandoned.lock().len();
            let queued_bindings = session.custody_cleanup.binding_leases.lock().len();
            checked.send(()).unwrap();
            dropping.join().unwrap();
            assert_eq!(outstanding, 0, "release mode {mode}");
            assert!(
                source_released,
                "source release precedes notification, mode {mode}"
            );
            assert_eq!(
                queued_roots, 0,
                "notification permits draining queued roots"
            );
            assert_eq!(
                queued_bindings, 0,
                "notification permits draining binding leases"
            );
        }
    }

    fn bind_fixture(
        session: &mut TestSession,
        source: &Arc<super::super::RuntimeLexicalScopeLease>,
        scope: ScopeId,
        generation: u64,
    ) -> SessionVarId {
        let settled = session
            .with_source_compiler_transaction(
                source.original_source().clone(),
                tidepool_toolchain::artifacts::CompileWorkload::Foreground,
                crate::CompilerTransactionCancellation::new(),
                None,
                |_| {},
                |session, _| {
                    let mut binding =
                        crate::session::prepared::tests::evaluated_publication_fixture(
                            &mut session.state,
                            "x",
                            generation,
                        );
                    binding.scope = scope;
                    let id = binding.id;
                    session.state.bind_in(scope, binding).unwrap();
                    id
                },
            )
            .unwrap();
        assert_eq!(
            settled.close(),
            &crate::CompilerTransactionClose::NotStarted
        );
        settled.into_outcome().action
    }

    fn major_collect(session: &mut TestSession) {
        session
            .state
            .require_prepared()
            .unwrap()
            .quiesce_and_collect_now()
            .unwrap();
    }

    fn assert_live_binding(session: &mut TestSession, scope: ScopeId, id: SessionVarId) {
        let entry = session.state.resolve_in(scope, "x").unwrap();
        assert_eq!(entry.id, id);
        let handle = entry.value.handle.raw();
        assert!(
            matches!(session.state.prepared_mut().unwrap().inspect_retained(handle).unwrap(),
            PreparedOuter::Constructor { fields, .. } if matches!(fields.as_slice(),
                [PreparedResult::Scalar(99)]))
        );
    }

    #[test]
    fn actor_checkout_settles_dropped_custody_before_scope_validation() {
        let mut session = TestSession::unbootstrapped(frunk::HNil, EmptyOutput, 1024, None);
        let source = session.mint_isolated_scope_with_lease().unwrap();
        let scope = source.scope();
        let id = bind_fixture(&mut session, &source, scope, 45);
        let context = SessionRunContext {
            lexical_scope: scope,
            resource_scope: RealmId::fresh(),
            ..SessionRunContext::ROOT
        };
        session
            .set_actor_execution(
                context,
                EffectRunPolicy::HandleOrSuspend,
                LivePayloadPolicy::HASKELL_EFFECT_VALUE,
            )
            .unwrap();
        let custody = session
            .retain_binding_custody_in(scope, "x", id)
            .unwrap()
            .unwrap();
        let handle = custody.handle.unwrap();
        drop(custody);
        assert!(session
            .state
            .prepared()
            .unwrap()
            .handle_slot(handle)
            .is_some());
        session
            .set_actor_execution(
                context,
                EffectRunPolicy::HandleOrSuspend,
                LivePayloadPolicy::HASKELL_EFFECT_VALUE,
            )
            .unwrap();
        assert!(session
            .state
            .prepared()
            .unwrap()
            .handle_slot(handle)
            .is_none());
        assert_live_binding(&mut session, scope, id);

        let abandoned = session.mint_isolated_scope_with_lease().unwrap();
        let expired_scope = abandoned.scope();
        drop(abandoned);
        assert!(session.state.scope_tree().is_live(expired_scope));
        assert!(matches!(
            session.set_actor_execution(
                SessionRunContext {
                    lexical_scope: expired_scope,
                    ..SessionRunContext::ROOT
                },
                EffectRunPolicy::SuspendAll,
                LivePayloadPolicy::HASKELL_EFFECT_CLOSURE,
            ),
            Err(ResidentError::Session(SessionError::DeadScope(scope))) if scope == expired_scope
        ));
        assert!(!session.state.scope_tree().is_live(expired_scope));
        assert_eq!(session.run_context(), context);
        assert_eq!(session.effect_policy(), EffectRunPolicy::HandleOrSuspend);
        assert_eq!(
            session.live_payload_policy(),
            LivePayloadPolicy::HASKELL_EFFECT_VALUE
        );
        assert_live_binding(&mut session, scope, id);
    }

    #[test]
    fn exact_reserved_binding_lease_survives_alias_shadowing_then_releases() {
        let mut session = TestSession::unbootstrapped(frunk::HNil, EmptyOutput, 1024, None);
        let scope = session.mint_scope(ScopeId::ROOT).unwrap();
        let source = session.adopt_initial_notebook_scope(scope).unwrap();
        let original = bind_fixture(&mut session, &source, scope, 599);
        let dependency = SessionVarId::from_extract(600);
        session
            .with_source_compiler_transaction(
                source.original_source().clone(),
                tidepool_toolchain::artifacts::CompileWorkload::Foreground,
                crate::CompilerTransactionCancellation::new(),
                None,
                |_| {},
                |session, settlement| {
                    let source_entry = session.state.bindings().get(original).unwrap();
                    let mut alias = tidepool_codegen::binding_table::BindingEntry {
                        name: source_entry.name.clone(),
                        id: source_entry.id,
                        module: source_entry.module,
                        value: source_entry.value.clone(),
                        type_display: source_entry.type_display.clone(),
                        defining_expr: None,
                        scope: source_entry.scope,
                    };
                    alias.id = dependency;
                    alias.module = SessionModule::val(Generation(600));
                    alias.value.identity.module = alias.module.module_name();
                    session
                        .state
                        .publish_alias_in(scope, alias, original, settlement)
                        .unwrap();
                },
            )
            .unwrap();
        // Reserve the future alias before publication; its source alias is retained transitively.
        let reserved = SessionVarId::from_extract(601);
        assert!(session.state.bindings().get(reserved).is_none());
        let lease = Arc::new(session.state.lease_binding_ids([reserved]));
        let shared = Arc::clone(&lease);
        let actual = reserved;
        session
            .with_source_compiler_transaction(
                source.original_source().clone(),
                tidepool_toolchain::artifacts::CompileWorkload::Foreground,
                crate::CompilerTransactionCancellation::new(),
                None,
                |_| {},
                |session, settlement| {
                    let source_entry = session.state.bindings().get(dependency).unwrap();
                    let mut alias = tidepool_codegen::binding_table::BindingEntry {
                        name: source_entry.name.clone(),
                        id: source_entry.id,
                        module: source_entry.module,
                        value: source_entry.value.clone(),
                        type_display: source_entry.type_display.clone(),
                        defining_expr: None,
                        scope: source_entry.scope,
                    };
                    alias.id = actual;
                    alias.module = SessionModule::val(Generation(601));
                    alias.value.identity.module = alias.module.module_name();
                    session
                        .state
                        .publish_alias_in(scope, alias, dependency, settlement)
                        .unwrap();
                },
            )
            .unwrap();
        bind_fixture(&mut session, &source, scope, 602);
        major_collect(&mut session);
        for id in [actual, dependency] {
            let entry = session
                .state
                .bindings()
                .get(id)
                .expect("exact leased alias or source");
            let handle = entry.value.handle.raw();
            assert!(session
                .state
                .prepared_mut()
                .unwrap()
                .inspect_retained(handle)
                .is_ok());
        }
        assert_eq!(session.outstanding_custody(), 1);
        drop(lease);
        assert_eq!(session.outstanding_custody(), 1);
        assert!(session.state.bindings().get(actual).is_some());
        drop(shared);
        assert_eq!(session.outstanding_custody(), 0);
        assert!(session.state.bindings().get(actual).is_none());
        assert!(session.state.bindings().get(dependency).is_none());
        assert!(session.state.bindings().get(original).is_some());
        major_collect(&mut session);
    }

    #[test]
    fn foreign_custody_never_enters_destination() {
        let mut source = TestSession::unbootstrapped(frunk::HNil, EmptyOutput, 1024, None);
        let mut destination = TestSession::unbootstrapped(frunk::HNil, EmptyOutput, 1024, None);
        let source_lease = source.mint_isolated_scope_with_lease().unwrap();
        let destination_lease = destination.mint_isolated_scope_with_lease().unwrap();
        bind_fixture(&mut source, &source_lease, ScopeId::ROOT, 47);
        let destination_id = bind_fixture(&mut destination, &destination_lease, ScopeId::ROOT, 47);
        let local = destination.retain_binding_custody("x").unwrap().unwrap();
        let foreign = source.retain_binding_custody("x").unwrap().unwrap();
        assert_ne!(
            foreign.handle, local.handle,
            "native handles are process-unique; ownership is still checked before hole access"
        );
        let hole = ResidentHole::plain("not-a-parked-hole");
        let before = destination.value_handle_count();
        for outcome in [
            tidepool_testing::with_settlement(|settlement| {
                destination.resume_framed_custody_classified(
                    hole.clone(),
                    &foreign,
                    DataConId(0),
                    vec![],
                    settlement,
                )
            }),
            tidepool_testing::with_settlement(|settlement| {
                destination.resume_framed_custody_sources_classified(
                    hole.clone(),
                    &foreign,
                    DataConId(0),
                    Vec::<i64>::new(),
                    settlement,
                )
            }),
            tidepool_testing::with_settlement(|settlement| {
                destination.resume_nested_custody_classified(
                    hole.clone(),
                    &foreign,
                    vec![DataConId(0)],
                    settlement,
                )
            }),
        ] {
            assert!(matches!(
                outcome,
                Err(ResidentResumeError::Rejected(ResidentError::ForeignCustody))
            ));
        }
        assert!(matches!(
            tidepool_testing::with_settlement(
                |settlement| destination.resume_handle_classified(hole, foreign, settlement)
            ),
            Err(ResidentResumeError::Rejected(ResidentError::ForeignCustody))
        ));
        source.settle_dropped_custody();
        let foreign = source.retain_binding_custody("x").unwrap().unwrap();
        assert!(matches!(
            destination.rehome_custody(foreign, RealmId::ROOT),
            Err(ResidentError::ForeignCustody)
        ));
        source.settle_dropped_custody();
        assert_eq!(destination.value_handle_count(), before);
        major_collect(&mut destination);
        assert_live_binding(&mut destination, ScopeId::ROOT, destination_id);
        drop(local);
        destination.settle_dropped_custody();
        assert_eq!(destination.value_handle_count(), before - 1);
        assert_live_binding(&mut destination, ScopeId::ROOT, destination_id);
    }

    #[test]
    fn exclusive_binding_custody_consumption_preserves_source_after_major_gc() {
        let mut session = TestSession::unbootstrapped(frunk::HNil, EmptyOutput, 1024, None);
        let source = session.mint_isolated_scope_with_lease().unwrap();
        let id = bind_fixture(&mut session, &source, ScopeId::ROOT, 41);
        let provenance = Arc::new(ProgramProvenance::default());
        session
            .state
            .record_binding_provenance(id.raw(), provenance.clone());
        let original = session.value_handle_count();
        let custody = session.retain_binding_custody("x").unwrap().unwrap();
        assert!(Arc::ptr_eq(&custody.provenance, &provenance));
        assert_eq!(session.value_handle_count(), original + 1);
        drop(custody);
        session.settle_dropped_custody();
        major_collect(&mut session);
        assert_live_binding(&mut session, ScopeId::ROOT, id);
        let custody = session.retain_binding_custody("x").unwrap().unwrap();
        let parcel = session.export_custody(custody).unwrap();
        major_collect(&mut session);
        assert_live_binding(&mut session, ScopeId::ROOT, id);
        drop(parcel);
        let custody = session.retain_binding_custody("x").unwrap().unwrap();
        let custody = session.rehome_custody(custody, RealmId::fresh()).unwrap();
        drop(custody);
        session.settle_dropped_custody();
        major_collect(&mut session);
        assert_live_binding(&mut session, ScopeId::ROOT, id);
        let custody = session.retain_binding_custody("x").unwrap().unwrap();
        let owner = RealmId::fresh();
        let custody = session.rehome_custody(custody, owner).unwrap();
        assert_eq!(session.close_realm(owner), (0, 1));
        drop(custody);
        major_collect(&mut session);
        assert_live_binding(&mut session, ScopeId::ROOT, id);
        assert_eq!(session.value_handle_count(), original);
    }

    #[test]
    fn exclusive_binding_custody_survives_source_scope_retirement() {
        for (retain_binding, retain_lexical) in [(false, false), (true, false), (false, true)] {
            let mut session = TestSession::unbootstrapped(frunk::HNil, EmptyOutput, 1024, None);
            let other_scope = session.mint_scope(ScopeId::ROOT).unwrap();
            let other_source = session.adopt_initial_notebook_scope(other_scope).unwrap();
            let other_id = bind_fixture(&mut session, &other_source, other_scope, 43);
            let other_provenance = Arc::new(ProgramProvenance::default());
            session
                .state
                .record_binding_provenance(other_id.raw(), Arc::clone(&other_provenance));
            let scope = session.mint_scope(ScopeId::ROOT).unwrap();
            let source = session.adopt_initial_notebook_scope(scope).unwrap();
            let id = bind_fixture(&mut session, &source, scope, 42);
            let provenance = Arc::new(ProgramProvenance::default());
            let weak = Arc::downgrade(&provenance);
            session
                .state
                .record_binding_provenance(id.raw(), Arc::clone(&provenance));
            let binding_lease = retain_binding.then(|| session.lease_bindings(&[id.var()]));
            let lexical_lease =
                retain_lexical.then(|| session.retain_lexical_scope(scope).unwrap());
            let retained_scope = lexical_lease.as_ref().map(|lease| lease.scope());
            let leased = retain_binding || retain_lexical;
            session
                .set_run_context(SessionRunContext {
                    lexical_scope: scope,
                    ..SessionRunContext::ROOT
                })
                .unwrap();
            let custody = session
                .retain_binding_custody_in(scope, "x", id)
                .unwrap()
                .unwrap();
            assert!(Arc::ptr_eq(&custody.provenance, &provenance));
            drop(provenance);
            let retained = custody.handle.unwrap();
            session.set_run_context(SessionRunContext::ROOT).unwrap();
            session.retire_scope(scope);
            drop(source);
            session.settle_dropped_custody();
            assert_eq!(session.state.bindings().get(id).is_some(), leased);
            assert_eq!(session.state.binding_provenance(id.raw()).is_some(), leased);
            assert!(Arc::ptr_eq(
                session.state.binding_provenance(other_id.raw()).unwrap(),
                &other_provenance
            ));
            assert!(
                Arc::ptr_eq(&weak.upgrade().unwrap(), &custody.provenance),
                "retained value keeps its original compiler metadata independently"
            );
            major_collect(&mut session);
            assert!(
                matches!(session.state.prepared_mut().unwrap().inspect_retained(retained).unwrap(),
                PreparedOuter::Constructor { fields, .. } if matches!(fields.as_slice(),
                    [PreparedResult::Scalar(99)]))
            );
            assert_live_binding(&mut session, other_scope, other_id);
            assert!(matches!(
                session.retain_binding_custody_in(scope, "x", id),
                Err(ResidentError::Session(SessionError::DeadScope(_)))
            ));
            drop(custody);
            session.settle_dropped_custody();
            assert_eq!(weak.upgrade().is_some(), leased);
            drop(binding_lease);
            drop(lexical_lease);
            assert_eq!(session.outstanding_custody(), 0);
            if let Some(retained_scope) = retained_scope {
                assert!(!session.state.scope_tree().is_live(retained_scope));
            }
            assert!(session.state.bindings().get(id).is_none());
            assert!(session.state.binding_provenance(id.raw()).is_none());
            assert!(
                weak.upgrade().is_none(),
                "last metadata share retires after the owning lease cleanup"
            );
            assert!(Arc::ptr_eq(
                session.state.binding_provenance(other_id.raw()).unwrap(),
                &other_provenance
            ));
            major_collect(&mut session);
            assert_live_binding(&mut session, other_scope, other_id);
            session.retire_scope(other_scope);
            drop(other_source);
            session.settle_dropped_custody();
            assert!(session.state.binding_provenance(other_id.raw()).is_none());
            major_collect(&mut session);
            assert_eq!(session.value_handle_count(), 0);
        }
    }

    #[test]
    fn exact_borrowed_binding_refusals_precede_hole_access_and_root_allocation() {
        let mut session = TestSession::unbootstrapped(frunk::HNil, EmptyOutput, 1024, None);
        let source = session.mint_isolated_scope_with_lease().unwrap();
        let id = bind_fixture(&mut session, &source, ScopeId::ROOT, 43);
        let capture = session.mint_detached_scope(ScopeId::ROOT).unwrap();
        session
            .set_run_context(SessionRunContext {
                lexical_scope: capture,
                ..SessionRunContext::ROOT
            })
            .unwrap();
        let hole = ResidentHole::plain("not-a-parked-hole");
        let before = session.value_handle_count();
        assert!(matches!(
            tidepool_testing::with_settlement(|settlement| session
                .resume_framed_binding_sources_classified(
                    &hole,
                    ScopeId::ROOT,
                    "x",
                    id,
                    DataConId(0),
                    Vec::<i64>::new(),
                    settlement
                )),
            Err(ResidentResumeError::Rejected(
                ResidentError::WrongContinuation { .. }
            ))
        ));
        assert_eq!(session.value_handle_count(), before);
        assert_eq!(session.outstanding_custody(), 0);
        // The detached capture retains the old root but original-name lookup
        // still refuses a later replacement of that exact request input.
        session.set_run_context(SessionRunContext::ROOT).unwrap();
        bind_fixture(&mut session, &source, ScopeId::ROOT, 44);
        session
            .set_run_context(SessionRunContext {
                lexical_scope: capture,
                ..SessionRunContext::ROOT
            })
            .unwrap();
        assert!(tidepool_testing::with_settlement(|settlement| session
            .resume_framed_binding_sources_classified(
                &hole,
                ScopeId::ROOT,
                "x",
                id,
                DataConId(0),
                Vec::<i64>::new(),
                settlement
            ))
        .unwrap()
        .is_none());
        let foreign_source = session.mint_isolated_scope_with_lease().unwrap();
        let foreign_scope = foreign_source.scope();
        let foreign_id = bind_fixture(&mut session, &foreign_source, foreign_scope, 45);
        assert!(matches!(
            tidepool_testing::with_settlement(|settlement| session
                .resume_framed_binding_sources_classified(
                    &hole,
                    foreign_scope,
                    "x",
                    foreign_id,
                    DataConId(0),
                    Vec::<i64>::new(),
                    settlement
                )),
            Err(ResidentResumeError::Rejected(ResidentError::Prepared(
                PreparedRuntimeError::SourceScopeAdmission
            )))
        ));
        session.retire_scope(foreign_scope);
        assert!(matches!(
            tidepool_testing::with_settlement(|settlement| session
                .resume_framed_binding_sources_classified(
                    &hole,
                    foreign_scope,
                    "x",
                    foreign_id,
                    DataConId(0),
                    Vec::<i64>::new(),
                    settlement
                )),
            Err(ResidentResumeError::Rejected(ResidentError::Session(
                SessionError::DeadScope(_)
            )))
        ));
        assert_eq!(session.outstanding_custody(), 0);
    }

    #[test]
    fn transfer_keeps_exact_lease_count_until_final_release() {
        let mut session = TestSession::unbootstrapped(frunk::HNil, EmptyOutput, 1024, None);
        let cleanup = Arc::clone(&session.custody_cleanup);
        let token = RootCustody::new(ValueHandle(1), cleanup.clone(), Arc::default());
        drop(cleanup);
        assert_eq!(session.outstanding_custody(), 1);
        let token = token.into_transfer().into_custody();
        assert_eq!(session.outstanding_custody(), 1);
        assert!(session.custody_cleanup.abandoned.lock().is_empty());
        drop(token);
        assert_eq!(
            session.custody_cleanup.abandoned.lock().as_slice(),
            &[ValueHandle(1)]
        );
        assert_eq!(session.outstanding_custody(), 0);
    }
}

#[cfg(test)]
mod authored_publication_tests {
    use super::exact_recovery_acceptance_tests::{
        begin_recovery_execution, complete_recovery_cell, owner, persist_empty_public,
        publish_recovery_world, recovery_world, TestSuccessor,
    };
    use super::*;
    use crate::session::recovery_test_fixture::{domain_state, graph, RecoveryFixture};
    use crate::session::{
        prepared, ModuleEnv, PersistentSession, PublicManifestCommit,
        RecoveryInitializationFailure, SessionId,
    };
    use tidepool_codegen::scope::ScopeId;

    #[derive(Clone)]
    struct EmptyOutput;

    impl OutputSink for EmptyOutput {
        fn drain(&self) -> Vec<String> {
            Vec::new()
        }
        fn snapshot(&self) -> Vec<String> {
            Vec::new()
        }
    }

    type TestSession = ResidentSession<frunk::HNil, EmptyOutput>;

    #[test]
    fn checked_interface_publication_conflict_preserves_private_prefix() {
        checked_interface_publication_failure(false);
    }

    #[test]
    fn checked_interface_publication_write_failure_preserves_private_prefix() {
        checked_interface_publication_failure(true);
    }

    #[test]
    fn checked_capture_completes_issued_binding_through_resident() {
        let mut fixture = checked_capture_fixture(SessionId(1000));
        let binder = &fixture.bound[0];
        let id = SessionVarId::from_extract(binder.var_id);
        let outcome = source_action(
            &mut fixture.resident,
            &fixture.original,
            |resident, report| {
                resident.run_bind_with_sites(
                    &binder.name,
                    fixture.compiled.code(),
                    binder,
                    fixture.reservation.value_generation().unwrap(),
                    report,
                )
            },
        )
        .unwrap();
        assert!(matches!(outcome, ResidentOutcome::Completed { .. }));
        assert_eq!(fixture.prefix.snapshot().compiler_prefix().next_item(), 1);
        let scope = fixture.execution.private_scope();
        assert_eq!(
            fixture
                .resident
                .state
                .resolve_in(scope, &binder.name)
                .unwrap()
                .id,
            id
        );
        let custody = fixture
            .resident
            .retain_binding_custody_in(scope, &binder.name, id)
            .unwrap()
            .unwrap();
        assert_eq!(
            fixture.resident.render_retained_preview(&custody, 64),
            Some("41".into())
        );
        assert!(fixture
            .resident
            .state
            .retained_checked_value_artifact(SessionModule::val(
                fixture.reservation.value_generation().unwrap()
            ))
            .is_some());
        let frozen = fixture
            .resident
            .freeze_private_execution(&fixture.execution)
            .unwrap();
        assert_eq!(frozen.native_write_ids(), [id]);
    }

    #[test]
    fn checked_capture_stage_requires_its_actual_issued_ticket_and_session() {
        fn stage(
            fixture: &mut CheckedCaptureFixture,
        ) -> (
            RunningCheckedTicket,
            CheckedCaptureTicket,
            CheckedCaptureStage,
        ) {
            let native = fixture
                .compiled
                .certification
                .as_ref()
                .unwrap()
                .checked_execution()
                .unwrap()
                .clone();
            let running = source_action(&mut fixture.resident, &fixture.original, |resident, _| {
                fixture
                    .prefix
                    .start(&resident.state, fixture.execution.private_scope(), native)
            })
            .unwrap();
            let ticket = running.completion().capture_ticket().unwrap();
            let stage = CheckedCaptureStage::prepare(&fixture.resident.state, &ticket).unwrap();
            (running, ticket, stage)
        }
        let mut own = checked_capture_fixture(SessionId(1002));
        let mut foreign = checked_capture_fixture(SessionId(1003));
        let (_own_running, own_ticket, own_stage) = stage(&mut own);
        let (_foreign_running, foreign_ticket, foreign_stage) = stage(&mut foreign);
        own_stage
            .validate(&own.resident.state, &own_ticket)
            .unwrap();
        foreign_stage
            .validate(&foreign.resident.state, &foreign_ticket)
            .unwrap();
        assert!(matches!(
            foreign_stage.validate(&own.resident.state, &own_ticket),
            Err(SessionError::StaleStagedDeclaration)
        ));
        assert!(matches!(
            own_stage.validate(&foreign.resident.state, &own_ticket),
            Err(SessionError::StaleStagedDeclaration)
        ));
        assert!(own.resident.state.binding_provenance_is_empty());
        assert!(foreign.resident.state.binding_provenance_is_empty());
        assert_eq!(own.prefix.snapshot().compiler_prefix().next_item(), 0);
        assert_eq!(foreign.prefix.snapshot().compiler_prefix().next_item(), 0);
    }

    #[test]
    fn checked_capture_rejects_invalid_second_binder_then_commits_the_actual_pair() {
        let mut fixture = checked_capture_fixture_from(
            SessionId(1001),
            include_str!("fixtures/checked-pattern-capture.hs"),
        );
        assert_eq!(fixture.bound.len(), 2);
        let scope = fixture.execution.private_scope();
        let module = SessionModule::val(fixture.reservation.value_generation().unwrap());
        let mut invalid = fixture.bound.clone();
        invalid[1].var_id = invalid[0].var_id;
        let before = fixture.prefix.snapshot();
        let refused = source_action(
            &mut fixture.resident,
            &fixture.original,
            |resident, report| {
                resident.run_projected_bind_with_sites(
                    "pair",
                    fixture.compiled.code(),
                    &invalid,
                    fixture.reservation.value_generation().unwrap(),
                    report,
                )
            },
        );
        assert!(matches!(
            refused,
            Err(ResidentError::Session(SessionError::InvalidBindingIdentity(error))) if error.id == SessionVarId::from_extract(invalid[0].var_id)
        ));
        assert!(Arc::ptr_eq(&before, &fixture.prefix.snapshot()));
        assert!(fixture
            .resident
            .state
            .retained_checked_value_artifact(module)
            .is_none());
        for binder in &fixture.bound {
            assert!(fixture
                .resident
                .current_binding_in(scope, &binder.name)
                .is_none());
            assert!(!fixture
                .resident
                .state
                .binding_provenance(binder.var_id)
                .is_some());
        }
        let mut extra = fixture.bound.clone();
        let mut added = extra[1].clone();
        added.var_id ^= 1 << 63;
        extra.push(added);
        for malformed in [&fixture.bound[..1], extra.as_slice()] {
            let refused = source_action(
                &mut fixture.resident,
                &fixture.original,
                |resident, report| {
                    resident.run_projected_bind_with_sites(
                        "pair",
                        fixture.compiled.code(),
                        malformed,
                        fixture.reservation.value_generation().unwrap(),
                        report,
                    )
                },
            );
            assert!(matches!(
                refused,
                Err(ResidentError::Session(SessionError::Compile(_)))
            ));
            assert!(Arc::ptr_eq(&before, &fixture.prefix.snapshot()));
            assert!(fixture
                .resident
                .state
                .retained_checked_value_artifact(module)
                .is_none());
            for binder in &fixture.bound {
                assert!(fixture
                    .resident
                    .current_binding_in(scope, &binder.name)
                    .is_none());
                assert!(fixture
                    .resident
                    .state
                    .binding_provenance(binder.var_id)
                    .is_none());
            }
        }
        let completed = source_action(
            &mut fixture.resident,
            &fixture.original,
            |resident, report| {
                resident.run_projected_bind_with_sites(
                    "pair",
                    fixture.compiled.code(),
                    &fixture.bound,
                    fixture.reservation.value_generation().unwrap(),
                    report,
                )
            },
        )
        .unwrap();
        assert!(matches!(
            completed,
            ResidentOutcome::CompletedWithoutResult { .. }
        ));
        assert_eq!(fixture.prefix.snapshot().compiler_prefix().next_item(), 1);
        assert!(fixture
            .resident
            .state
            .retained_checked_value_artifact(module)
            .is_some());
        for binder in &fixture.bound {
            let id = SessionVarId::from_extract(binder.var_id);
            assert_eq!(
                fixture
                    .resident
                    .current_binding_in(scope, &binder.name)
                    .unwrap()
                    .0,
                id
            );
            assert!(fixture
                .resident
                .state
                .binding_provenance(binder.var_id)
                .is_some());
        }
        fixture
            .resident
            .freeze_private_execution(&fixture.execution)
            .unwrap();
    }

    struct CheckedCaptureFixture {
        root: tempfile::TempDir,
        original: Arc<super::super::RuntimeLexicalScopeLease>,
        resident: TestSession,
        execution: Arc<super::super::PrivateExecutionAdmission>,
        checked: super::super::turn::CellCheck,
        prefix: Arc<super::super::RuntimeCheckedPrefix>,
        reservation: Arc<super::super::RuntimeCheckedItemAdmission>,
        bound: Vec<BoundBinder>,
        compiled: super::super::turn::CompiledTurn,
    }

    #[test]
    fn produced_native_capture_requires_its_actual_acquired_slot_and_row() {
        use super::super::turn::{consume_cell_program_item, TurnResult};
        use tidepool_toolchain::linked_native::AcquiredNativeImport;
        let CheckedCaptureFixture {
            root: _root,
            original,
            mut resident,
            execution,
            checked,
            prefix,
            reservation,
            bound,
            compiled,
        } = checked_capture_fixture_from(
            SessionId(1013),
            include_str!("fixtures/checked-produced-native-capture.hs"),
        );
        let source_module = SessionModule::val(reservation.value_generation().unwrap());
        // A later item's code can be compiled before any of the live bindings
        // it demands exist. Even on the same prefix it cannot replace its sibling.
        let CheckedStep::Executable(consumer) = resident
            .checked_step(&prefix, &checked.checked_item(2).unwrap())
            .unwrap()
        else {
            panic!("capture consumer must be executable")
        };
        let CheckedStep::Executable(producer) =
            resident.checked_step(&prefix, reservation.item()).unwrap()
        else {
            panic!("capture producer must be executable")
        };
        assert!(matches!(
            resident
                .checked_step(&prefix, &checked.checked_item(1).unwrap())
                .unwrap(),
            CheckedStep::Declaration
        ));
        let consumer = std::thread::spawn(move || consumer.prepare().unwrap());
        let producer = producer.prepare().unwrap();
        let consumer = consumer.join().unwrap();
        assert!(matches!(
            consumer.0.native_plan(&compiled.code()),
            Err(PreparedRuntimeError::MissingPreparedNativeImage)
        ));
        assert_eq!(prefix.snapshot().compiler_prefix().next_item(), 0);
        use tidepool_codegen::prepared_program::CompiledProgram;
        let compiled_count = CompiledProgram::successful_image_compilations();
        // Exercise an image hit while the machine still has no corresponding
        // slots. Release the first request before resolving the second one.
        let CheckedStep::Executable(warm) =
            resident.checked_step(&prefix, reservation.item()).unwrap()
        else {
            panic!("capture producer must still be executable")
        };
        let warm = warm.prepare().unwrap();
        drop(producer);
        assert_eq!(
            compiled_count,
            CompiledProgram::successful_image_compilations()
        );
        source_action(&mut resident, &original, |resident, report| {
            resident.run_checked_item_with_images(compiled.code(), &bound, warm, report)
        })
        .unwrap();
        assert_eq!(
            compiled_count,
            CompiledProgram::successful_image_compilations()
        );
        let produced = resident
            .state
            .retained_checked_value_artifact(source_module)
            .unwrap()
            .clone();
        let declaration = source_action(&mut resident, &original, |resident, _| {
            resident.admit_checked_item(prefix.clone(), checked.checked_item(1).unwrap())
        })
        .unwrap();
        source_action(&mut resident, &original, |resident, _| {
            resident.adopt_checked_declaration(declaration)
        })
        .unwrap();
        let next = source_action(&mut resident, &original, |resident, _| {
            resident.admit_checked_item(prefix.clone(), checked.checked_item(2).unwrap())
        })
        .unwrap();
        let TurnResult::Bind {
            bound, compiled, ..
        } = consume_cell_program_item(next.clone()).unwrap()
        else {
            panic!("the native capture consumer must be a checked binding");
        };
        let target = compiled
            .certification
            .as_ref()
            .unwrap()
            .linked_target
            .as_ref()
            .unwrap();
        let retained = target
            .acquired()
            .find_map(|owner| {
                owner
                    .imports()
                    .enumerate()
                    .find_map(|(index, import)| match import {
                        AcquiredNativeImport::Retained {
                            requirement,
                            binding,
                        } if requirement.identity().occurrence == "capturedForNative" => Some((
                            owner.clone(),
                            u32::try_from(index).unwrap(),
                            binding,
                            requirement,
                        )),
                        _ => None,
                    })
            })
            .expect("NOINLINE must retain a real acquired native import of the produced value");
        assert!(retained
            .0
            .matches_retained_checked_value(retained.1, retained.2, &produced)
            .unwrap());
        assert!(!retained
            .0
            .matches_retained_checked_value(u32::MAX, retained.2, &produced)
            .unwrap());
        let mut foreign_binding = retained.2;
        foreign_binding.selection.0[0] ^= 0x80;
        assert!(!retained
            .0
            .matches_retained_checked_value(retained.1, foreign_binding, &produced)
            .unwrap());
        assert!(matches!(
            target
                .verify_retained_slot(&retained.0, retained.1, retained.2, &retained.3)
                .unwrap(),
            tidepool_toolchain::linked_native::VerifiedRetainedSlotDemander::PriorProgramStage(_)
        ));
        assert!(target
            .verify_retained_slot(&retained.0, u32::MAX, retained.2, &retained.3)
            .is_err());
        assert!(target
            .verify_retained_slot(&retained.0, retained.1, foreign_binding, &retained.3)
            .is_err());
        let wrong_leaf = tidepool_repr::native_code::NativeRetainedRequirement::new(
            retained.3.identity().clone(),
            retained.3.generation() + 1,
            retained.3.type_artifact().copied(),
        );
        assert!(target
            .verify_retained_slot(&retained.0, retained.1, retained.2, &wrong_leaf)
            .is_err());
        let compiled_count = CompiledProgram::successful_image_compilations();
        source_action(&mut resident, &original, |resident, report| {
            resident.run_checked_item_with_images(compiled.code(), &bound, consumer, report)
        })
        .unwrap();
        assert_eq!(
            compiled_count,
            CompiledProgram::successful_image_compilations()
        );
        assert_eq!(prefix.snapshot().compiler_prefix().next_item(), 3);
        let unrelated = resident
            .state
            .retained_checked_value_artifact(SessionModule::val(next.value_generation().unwrap()))
            .unwrap();
        assert!(!retained
            .0
            .matches_retained_checked_value(retained.1, retained.2, unrelated)
            .unwrap());
        resident.freeze_private_execution(&execution).unwrap();
    }

    #[test]
    fn native_retained_resolution_visits_distinct_acquisitions_and_anchored_descendants() {
        use super::super::prepared::NativeInstantiationPlan;
        use super::super::turn::{consume_cell_program_item, TurnPurpose, TurnResult};
        use tidepool_toolchain::linked_native::{AcquiredNativeImport, NativeOccurrenceId};

        let CheckedCaptureFixture {
            root: _root,
            original,
            mut resident,
            execution,
            checked,
            prefix,
            reservation,
            bound,
            compiled,
        } = checked_capture_fixture_from(
            SessionId(1014),
            include_str!("fixtures/checked-native-resolver-history.hs"),
        );
        source_action(&mut resident, &original, |resident, report| {
            resident.run_bind_with_sites(
                &bound[0].name,
                compiled.code(),
                &bound[0],
                reservation.value_generation().unwrap(),
                report,
            )
        })
        .unwrap();
        let declaration = source_action(&mut resident, &original, |resident, _| {
            resident.admit_checked_item(prefix.clone(), checked.checked_item(1).unwrap())
        })
        .unwrap();
        source_action(&mut resident, &original, |resident, _| {
            resident.adopt_checked_declaration(declaration)
        })
        .unwrap();
        let scope = execution.private_scope();
        let producer_target = compiled
            .certification
            .as_ref()
            .unwrap()
            .linked_target
            .as_ref()
            .unwrap()
            .clone();
        #[derive(Clone, Copy, PartialEq, Eq)]
        enum Probe {
            Resolve,
            RefuseSecond,
            SubstituteFirst,
            WrongItem,
            WrongAdmission,
            MissingContext,
        }

        // This callback exercises traversal only. The neighboring acquired-slot
        // test checks actual row, ordinal and full-binding authentication.
        let probe = |resident: &mut TestSession,
                     compiled: &super::super::turn::CompiledTurn,
                     mode: Probe,
                     expect_anchor: bool| {
            let code = compiled.code();
            let certification = code.certification().unwrap();
            let TurnPurpose::Execution { execution, prefix } = certification.purpose() else {
                panic!("fixture must issue an actual checked execution");
            };
            let linked = certification.linked_target.as_ref().unwrap();
            let retained_owners = linked
                .acquired()
                .filter(|owner| {
                    owner
                        .imports()
                        .any(|import| matches!(import, AcquiredNativeImport::Retained { .. }))
                })
                .map(|owner| owner.occurrence())
                .collect::<std::collections::BTreeSet<_>>();
            assert!(
                retained_owners.len() >= 2,
                "fixture must emit distinct acquired HOME groups with real retained slots"
            );
            let parents = linked
                .imports()
                .iter()
                .filter_map(|import| match import {
                    tidepool_toolchain::linked_native::LinkedNativeTargetImport::Code {
                        acquired,
                        ..
                    } if acquired.imports().any(|child| {
                        matches!(child,
                        AcquiredNativeImport::Code { acquired: descendant, .. }
                        if retained_owners.contains(&descendant.occurrence()))
                    }) =>
                    {
                        Some(acquired.code().id())
                    }
                    _ => None,
                })
                .collect::<std::collections::BTreeSet<_>>();
            assert!(
                !parents.is_empty(),
                "target must reach a retained descendant through an acquired parent"
            );
            let inputs = prefix
                .scoped_inputs_for(&resident.state, execution)
                .unwrap();
            let plan = Arc::new(
                NativeInstantiationPlan::prepare_code(
                    &code,
                    &resident.state.certified_image_registry(),
                )
                .unwrap(),
            );
            assert!(
                matches!(
                    super::super::prepared::ClosedInstantiationPlan::restrict(plan.clone()),
                    Err(PreparedRuntimeError::CertifiedTargetOwners { .. }),
                ),
                "a real retained plan cannot enter the closed installation path"
            );
            let wrong_item = checked.checked_item(0).unwrap();
            let mut wrong_admission = prefix.admission().digest();
            wrong_admission[0] ^= 0x80;
            let expected = match mode {
                Probe::WrongItem => Some((&wrong_item, prefix.admission().digest())),
                Probe::WrongAdmission => Some((execution.item(), wrong_admission)),
                Probe::MissingContext => None,
                _ => Some((execution.item(), prefix.admission().digest())),
            };
            let selection = resident
                .state
                .bindings()
                .native_domain_selection_in(resident.state.scope_tree(), scope)
                .unwrap();
            let before = resident.state.residency().unwrap();
            let mut resolved = Vec::<NativeOccurrenceId>::new();
            let mut first_authorization: Option<super::super::admission::AuthorizedRetainedValue> =
                None;
            let anchors = selection
                .roots()
                .keys()
                .filter(|key| parents.contains(&key.binding))
                .count();
            // The session owns mutable permit bookkeeping and validates the
            // selected physical witnesses before traversing retained imports.
            let result = resident.state.instantiate_native_plan_in(
                scope,
                &plan,
                expected,
                selection,
                |requirement| {
                    let value = inputs.resolve_native_requirement(
                        prefix,
                        execution,
                        linked,
                        requirement,
                    )?;
                    {
                        let occurrence = requirement
                            .owner()
                            .home()
                            .expect("HOME fixture")
                            .occurrence();
                        assert!(retained_owners.contains(&occurrence));
                        if !resolved.contains(&occurrence) {
                            resolved.push(occurrence);
                            if resolved.len() == 2 {
                                match mode {
                                    Probe::RefuseSecond => {
                                        return Err(PreparedRuntimeError::certified_target_owners())
                                    }
                                    Probe::SubstituteFirst => {
                                        return Ok(first_authorization.as_ref().unwrap().clone())
                                    }
                                    Probe::Resolve
                                    | Probe::WrongItem
                                    | Probe::WrongAdmission
                                    | Probe::MissingContext => {}
                                }
                            }
                        }
                    }
                    let digest = prefix.admission().digest();
                    assert!(value.matches_slot(execution.item(), digest, linked, requirement));
                    assert!(!value.matches_slot(
                        &checked.checked_item(0).unwrap(),
                        digest,
                        linked,
                        requirement
                    ));
                    let mut wrong_digest = digest;
                    wrong_digest[0] ^= 0x80;
                    assert!(!value.matches_slot(
                        execution.item(),
                        wrong_digest,
                        linked,
                        requirement
                    ));
                    assert!(!value.matches_slot(
                        execution.item(),
                        digest,
                        &producer_target,
                        requirement
                    ));
                    if first_authorization.is_none() {
                        first_authorization = Some(value.clone());
                    }
                    Ok(value)
                },
            );
            assert_eq!(
                resident.state.residency().unwrap(),
                before,
                "resolution must finish or refuse before native installation"
            );
            if mode != Probe::Resolve {
                assert!(matches!(
                    result,
                    Err(PreparedRuntimeError::CertifiedTargetOwners { .. })
                ));
                assert_eq!(
                    resolved.len(),
                    match mode {
                        Probe::MissingContext => 0,
                        Probe::WrongItem | Probe::WrongAdmission => 1,
                        _ => 2,
                    }
                );
            } else {
                let instantiation = result.expect("unchanged acquired obligations must resolve");
                let digest = prefix.admission().digest();
                inputs
                    .validate_native_values(
                        &resident.state,
                        execution.item(),
                        digest,
                        linked,
                        instantiation.retained_values(),
                    )
                    .unwrap();
                assert!(inputs
                    .validate_native_values(
                        &resident.state,
                        &checked.checked_item(0).unwrap(),
                        digest,
                        linked,
                        instantiation.retained_values()
                    )
                    .is_err());
                let mut wrong_digest = digest;
                wrong_digest[0] ^= 0x80;
                assert!(inputs
                    .validate_native_values(
                        &resident.state,
                        execution.item(),
                        wrong_digest,
                        linked,
                        instantiation.retained_values()
                    )
                    .is_err());
                assert!(inputs
                    .validate_native_values(
                        &resident.state,
                        execution.item(),
                        digest,
                        &producer_target,
                        instantiation.retained_values()
                    )
                    .is_err());
                assert_eq!(
                    resolved
                        .iter()
                        .copied()
                        .collect::<std::collections::BTreeSet<_>>(),
                    retained_owners
                );
            }
            if expect_anchor {
                assert!(
                    anchors > 0,
                    "second execution must observe a real installed anchor"
                );
            } else {
                assert_eq!(anchors, 0);
            }
        };
        let mut installed_handles = None;
        for index in 2..4 {
            let next = source_action(&mut resident, &original, |resident, _| {
                resident.admit_checked_item(prefix.clone(), checked.checked_item(index).unwrap())
            })
            .unwrap();
            let TurnResult::Bind {
                bound, compiled, ..
            } = consume_cell_program_item(next.clone()).unwrap()
            else {
                panic!("fixture consumer must be a checked binding");
            };
            probe(&mut resident, &compiled, Probe::RefuseSecond, index == 3);
            probe(&mut resident, &compiled, Probe::SubstituteFirst, index == 3);
            probe(&mut resident, &compiled, Probe::WrongItem, index == 3);
            probe(&mut resident, &compiled, Probe::WrongAdmission, index == 3);
            probe(&mut resident, &compiled, Probe::MissingContext, index == 3);
            probe(&mut resident, &compiled, Probe::Resolve, index == 3);
            source_action(&mut resident, &original, |resident, report| {
                resident.run_bind_with_sites(
                    &bound[0].name,
                    compiled.code(),
                    &bound[0],
                    next.value_generation().unwrap(),
                    report,
                )
            })
            .unwrap();
            let handles = resident
                .state
                .bindings()
                .source_instances_in(resident.state.scope_tree(), scope)
                .iter()
                .map(|lease| lease.handle())
                .collect::<Vec<_>>();
            if let Some(previous) = &installed_handles {
                assert_eq!(
                    &handles, previous,
                    "anchored reuse must preserve the original installed source instances"
                );
            } else {
                assert!(!handles.is_empty());
                installed_handles = Some(handles);
            }
        }
        assert_eq!(prefix.snapshot().compiler_prefix().next_item(), 4);
        resident.freeze_private_execution(&execution).unwrap();
    }

    fn parked_terminal_fixture(session: SessionId) -> (CheckedCaptureFixture, ResidentHole) {
        let mut fixture = checked_capture_fixture_with_effects(
            session,
            include_str!("fixtures/checked-terminal-interrupted-binding.hs"),
            &[tidepool_mcp::agent_tools_decl()],
        );
        fixture
            .resident
            .set_actor_execution(
                SessionRunContext {
                    lexical_scope: fixture.execution.private_scope(),
                    ..SessionRunContext::ROOT
                },
                EffectRunPolicy::SuspendAll,
                LivePayloadPolicy::HASKELL_EFFECT_VALUE,
            )
            .unwrap();
        let binder = &fixture.bound[0];
        let outcome = source_action(
            &mut fixture.resident,
            &fixture.original,
            |resident, report| {
                resident.run_bind_with_sites(
                    &binder.name,
                    fixture.compiled.code(),
                    binder,
                    fixture.reservation.value_generation().unwrap(),
                    report,
                )
            },
        )
        .unwrap();
        let ResidentOutcome::Suspended { hole, .. } = outcome else {
            panic!("the checked binding must reach its actual AgentTools effect");
        };
        assert_eq!(fixture.resident.parked.len(), 1);
        assert!(fixture
            .resident
            .freeze_private_execution(&fixture.execution)
            .is_err());
        (fixture, hole)
    }

    #[test]
    fn terminal_transfer_requires_its_actual_private_root_and_retires_once() {
        let (mut own, hole) = parked_terminal_fixture(SessionId(1030));
        let (mut foreign, foreign_hole) = parked_terminal_fixture(SessionId(1031));
        let before = own.prefix.snapshot();
        assert!(own
            .resident
            .settle_terminal_transfer(Some(&foreign.execution), hole.clone(), RealmId::ROOT,)
            .is_err());
        assert!(own
            .resident
            .settle_terminal_transfer(None, hole.clone(), RealmId::ROOT,)
            .is_err());
        assert!(own
            .resident
            .settle_terminal_transfer(Some(&own.execution), hole.clone(), RealmId(u64::MAX),)
            .is_err());
        assert_eq!(own.resident.parked.len(), 1);
        assert!(Arc::ptr_eq(&before, &own.prefix.snapshot()));
        let entry = &mut own.resident.parked[0];
        let root = entry.seed.checked.root().unwrap().clone();
        let actual = std::mem::replace(
            &mut entry.seed.checked,
            HoleCheckedAuthority::BorrowedChild(ChildCallbackCustody {
                parent: entry.id,
                lexical_scope: entry.seed.lexical_scope,
                parent_realm: RealmId::ROOT,
                relationship: ChildBorrowKind::GreenThread,
                checked: Some(root.child_borrow(ChildBorrowKind::GreenThread)),
            }),
        );
        assert!(own
            .resident
            .settle_terminal_transfer(Some(&own.execution), hole.clone(), RealmId::ROOT,)
            .is_err());
        assert_eq!(own.resident.parked.len(), 1);
        own.resident.parked[0].seed.checked = actual;
        assert!(Arc::ptr_eq(&before, &own.prefix.snapshot()));
        let source_fence = own.original.source_admission().fence().unwrap();
        assert!(matches!(
            own.resident.settle_terminal_transfer(
                Some(&own.execution),
                hole.clone(),
                RealmId::ROOT
            ),
            Err(ResidentError::Session(SessionError::SourceAdmission(
                super::super::SourceAdmissionError::Closed { .. }
            )))
        ));
        assert_eq!(own.resident.parked.len(), 1);
        assert!(Arc::ptr_eq(&before, &own.prefix.snapshot()));
        source_fence.reopen(own.original.original_source()).unwrap();
        let native_before = own.resident.residency().unwrap();
        assert_eq!(
            own.resident
                .settle_terminal_transfer(Some(&own.execution), hole.clone(), RealmId::ROOT,)
                .unwrap(),
            TerminalTransferCompletion::CheckedPrefix {
                terminal_item: 0,
                unrun_suffix: 1,
            }
        );
        assert!(own.resident.parked.is_empty());
        let native_after = own.resident.residency().unwrap();
        assert_eq!(native_after.parked + 1, native_before.parked);
        assert!(own
            .resident
            .settle_terminal_transfer(Some(&own.execution), hole, RealmId::ROOT,)
            .is_err());
        assert_eq!(
            own.prefix.snapshot().compiler_prefix().next_item(),
            0,
            "terminal interruption does not claim the unfinished binding's captures"
        );
        assert!(own
            .resident
            .current_binding_in(own.execution.private_scope(), "terminalInterrupted")
            .is_none());
        let frozen = own
            .resident
            .freeze_private_execution(&own.execution)
            .unwrap();
        assert!(frozen.native_write_ids().is_empty());
        foreign
            .resident
            .abort_continuation(foreign_hole.cont_id())
            .unwrap();
    }

    #[test]
    fn terminal_transfer_source_fence_after_native_retirement_cannot_become_ready() {
        let (mut fixture, hole) = parked_terminal_fixture(SessionId(1032));
        let admission = fixture.original.source_admission().clone();
        fixture.resident.terminal_retirement_observer = Some(Box::new(move || {
            admission.fence().unwrap();
        }));
        assert!(matches!(
            fixture.resident.settle_terminal_transfer(
                Some(&fixture.execution),
                hole,
                RealmId::ROOT
            ),
            Err(ResidentError::Session(SessionError::SourceAdmission(
                super::super::SourceAdmissionError::Closed { .. }
            )))
        ));
        assert!(
            fixture.resident.parked.is_empty(),
            "native retirement already committed"
        );
        assert_eq!(fixture.resident.residency().unwrap().parked, 0);
        assert_eq!(
            fixture.execution.checked_progress(),
            tidepool_toolchain::compiler_world::PrivateCheckedItemProgress::Started,
            "a source fence cannot mask an incorrectly installed ready frontier"
        );
        assert!(fixture
            .resident
            .freeze_private_execution(&fixture.execution)
            .is_err());
        assert_eq!(fixture.prefix.snapshot().compiler_prefix().next_item(), 0);
        assert!(fixture
            .resident
            .current_binding_in(fixture.execution.private_scope(), "terminalInterrupted")
            .is_none());
    }

    fn checked_capture_fixture(session: SessionId) -> CheckedCaptureFixture {
        checked_capture_fixture_from(
            session,
            include_str!("fixtures/checked-interface-publication.hs"),
        )
    }

    fn checked_capture_fixture_from(session: SessionId, source: &str) -> CheckedCaptureFixture {
        checked_capture_fixture_with_effects(session, source, &[])
    }

    fn checked_capture_fixture_with_effects(
        session: SessionId,
        source: &str,
        declarations: &[tidepool_mcp::EffectDecl],
    ) -> CheckedCaptureFixture {
        use super::world_cell_test_support::{
            bootstrap_world_for, plan_fixture_cell_for, InputRecipe,
        };
        use crate::session::turn::{
            consume_cell_program_item, finish_cell_program_admitted, prepare_cell_program_admitted,
        };
        use crate::session::TurnResult;
        use tidepool_testing::effect_surface::TestEffectSurface;
        tidepool_testing::eval_harness::require_extract();
        let root = tempfile::tempdir().unwrap();
        let effects = TestEffectSurface::minimal(declarations).unwrap();
        let preamble = if declarations.is_empty() {
            effects.preamble().to_owned()
        } else {
            crate::session::insert_preamble_imports(
                effects.preamble(),
                "Tidepool.Actors.Internal.Agent (installRequestReceiver)",
            )
        };
        let mut includes = effects.include_paths().to_vec();
        if !declarations.is_empty() {
            includes.push(tidepool_testing::eval_harness::actor_sources_path());
        }
        let recipe = InputRecipe::capture(preamble, effects.row().to_owned(), includes);
        let library = SessionLib::open(session, root.path(), ModuleEnv::standalone_default())
            .unwrap()
            .with_validation_include(recipe.include.clone());
        let mut resident =
            TestSession::unbootstrapped(frunk::HNil, EmptyOutput, 1024 * 1024, Some(library));
        let original = resident.mint_notebook_scope_with_lease(None).unwrap();
        let public = original.scope();
        resident
            .set_run_context(SessionRunContext {
                lexical_scope: public,
                ..Default::default()
            })
            .unwrap();
        bootstrap_world_for(&mut resident, &recipe, &original);
        let execution = Arc::new(
            source_action(&mut resident, &original, |resident, _| {
                resident.begin_private_execution(public)
            })
            .unwrap(),
        );
        let admission =
            plan_fixture_cell_for(&mut resident, &recipe, source, execution.clone()).unwrap();
        let prepared = original
            .with_source_compiler_transaction(
                tidepool_toolchain::artifacts::CompileWorkload::Foreground,
                crate::CompilerTransactionCancellation::new(),
                None,
                |_| {},
                |owner, settlement| prepare_cell_program_admitted(owner, admission, settlement),
            )
            .unwrap();
        let (checked, program) = finish_cell_program_admitted(prepared).unwrap();
        let first = checked.checked_item(0).unwrap();
        let prefix = resident.begin_cell_program(program).unwrap().unwrap();
        resident
            .set_run_context(SessionRunContext {
                lexical_scope: execution.private_scope(),
                ..Default::default()
            })
            .unwrap();
        let reservation = source_action(&mut resident, &original, |resident, _| {
            resident.admit_checked_item(prefix.clone(), first.clone())
        })
        .unwrap();
        let TurnResult::Bind {
            bound, compiled, ..
        } = consume_cell_program_item(reservation.clone()).unwrap()
        else {
            panic!("expected checked binding");
        };
        CheckedCaptureFixture {
            root,
            original,
            resident,
            execution,
            checked,
            prefix,
            reservation,
            bound,
            compiled,
        }
    }

    fn checked_interface_publication_failure(write_failure: bool) {
        use std::os::unix::fs::PermissionsExt;
        let CheckedCaptureFixture {
            root,
            original,
            mut resident,
            execution,
            checked,
            prefix,
            reservation,
            bound,
            compiled,
        } = checked_capture_fixture(SessionId(999));
        let public = original.scope();
        let module = tidepool_repr::SessionModule::val(reservation.value_generation().unwrap());
        let path = root.path().join(module.relative_hi_path());
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        struct RestorePermissions(PathBuf, std::fs::Permissions);
        impl Drop for RestorePermissions {
            fn drop(&mut self) {
                std::fs::set_permissions(&self.0, self.1.clone()).unwrap();
            }
        }
        let restore = if write_failure {
            if path.exists() {
                std::fs::remove_file(&path).unwrap();
            }
            let parent = path.parent().unwrap().to_path_buf();
            let original = std::fs::metadata(&parent).unwrap().permissions();
            std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o500)).unwrap();
            Some(RestorePermissions(parent, original))
        } else {
            std::fs::write(&path, b"conflicting immutable interface").unwrap();
            None
        };
        let before = prefix.snapshot();
        let public_bindings = resident.workbench_bindings_in(public);
        let outcome = source_action(&mut resident, &original, |resident, settlement| {
            resident.run_bind_with_sites(
                "checkedPublication",
                compiled.code(),
                &bound[0],
                reservation.value_generation().unwrap(),
                settlement,
            )
        });
        drop(restore);
        let error = outcome.err().expect("interface publication must fail");
        let ResidentError::Session(SessionError::Io(error)) = error else {
            panic!("expected owning I/O refusal, got {error:?}");
        };
        assert_eq!(
            error.kind(),
            if write_failure {
                std::io::ErrorKind::PermissionDenied
            } else {
                std::io::ErrorKind::InvalidData
            }
        );
        assert!(Arc::ptr_eq(&before, &prefix.snapshot()));
        assert!(resident.state.retained_value_interface(module).is_none());
        assert_eq!(resident.workbench_bindings_in(public), public_bindings);
        if write_failure {
            assert!(!path.exists());
        } else {
            assert_eq!(
                std::fs::read(&path).unwrap(),
                b"conflicting immutable interface"
            );
        }
        let id = SessionVarId::from_extract(bound[0].var_id);
        assert!(
            resident.state.bindings().get(id).is_none(),
            "row refusal must precede private binding installation"
        );
        assert!(resident.state.binding_provenance(id.raw()).is_none());
        drop(before);
        drop(compiled);
        drop(checked);
        drop(reservation);
        drop(prefix);
        drop(execution);
        resident.state.reap_admission_leases();
        assert!(
            resident.state.bindings().get(id).is_none(),
            "last private lease release retires native binding"
        );
    }

    fn startup_session() -> (tempfile::TempDir, TestSession) {
        let root = tempfile::tempdir().unwrap();
        let library =
            SessionLib::open(SessionId(402), root.path(), ModuleEnv::standalone_default()).unwrap();
        let session = TestSession::unbootstrapped(frunk::HNil, EmptyOutput, 1024, Some(library));
        (root, session)
    }

    #[test]
    fn inspection_key_invalidates_hidden_inherited_binding_projection() {
        let bind = |session: &mut TestSession, scope: ScopeId, generation| {
            let entry = crate::session::prepared::tests::evaluated_publication_fixture(
                &mut session.state,
                "x",
                generation,
            );
            let id = entry.id;
            session.state.bind_in(scope, entry).unwrap();
            id
        };
        let (_root, mut session) = startup_session();
        let original = session.state.mint_notebook_scope_with_lease(None).unwrap();
        let parent = session.mint_isolated_scope();
        let _parent = session.adopt_initial_notebook_scope(parent).unwrap();
        let id = source_action(&mut session, &original, |session, _| {
            bind(session, parent, 701)
        });
        let child = session.mint_scope(parent).unwrap();
        let before = session.state.compile_view_key_in(child).unwrap();
        let visible = session.compile_view_in(child).unwrap();
        let witness = session
            .state
            .bindings()
            .scope_witness(session.state.scope_tree(), child);
        let binder = BoundBinder {
            name: "x".into(),
            var_id: id.raw(),
            module: SessionModule::val(Generation(701)).module_name(),
            tier: ValueTier::ForceData,
            type_display: "Int".into(),
            root_head: None,
            host_authority: None,
        };
        session.hide_host_binding_in(parent, &binder).unwrap();
        assert_eq!(
            session
                .state
                .bindings()
                .scope_witness(session.state.scope_tree(), child),
            witness
        );
        let hidden_key = session.state.compile_view_key_in(child).unwrap();
        assert!(hidden_key != before);
        let hidden = session.compile_view_in(child).unwrap();
        assert!(!hidden.is_current_for(&visible));
        session.hide_host_binding_in(parent, &binder).unwrap();
        assert!(session.state.compile_view_key_in(child).as_ref() == Some(&hidden_key));
        session.retire_binding_owner(id);
        assert!(
            session.state.resolve_in(child, "x").is_some(),
            "frozen child retains exact binding"
        );
        assert!(session.state.compile_view_key_in(child).as_ref() != Some(&hidden_key));
        assert!(!session
            .compile_view_in(child)
            .unwrap()
            .is_current_for(&hidden));

        let orphan_owner = session.mint_isolated_scope();
        let _orphan = session.adopt_initial_notebook_scope(orphan_owner).unwrap();
        let orphan = source_action(&mut session, &original, |session, _| {
            bind(session, orphan_owner, 702)
        });
        let orphan_binder = BoundBinder {
            var_id: orphan.raw(),
            module: SessionModule::val(Generation(702)).module_name(),
            ..binder
        };
        session
            .hide_host_binding_in(orphan_owner, &orphan_binder)
            .unwrap();
        session.state.retire_scope(orphan_owner);
        assert!(session.hidden_host_bindings.contains_key(&orphan));
        let before_prune = session.state.compile_view_key_in(child).unwrap();
        session.prune_binding_metadata();
        assert!(!session.hidden_host_bindings.contains_key(&orphan));
        let after_prune = session.state.compile_view_key_in(child).unwrap();
        assert!(after_prune != before_prune);
        session.prune_binding_metadata();
        assert!(session.state.compile_view_key_in(child).as_ref() == Some(&after_prune));
    }

    #[test]
    fn never_visible_input_retirement_keeps_hidden_classification_until_last_lease() {
        let (_root, mut session) = startup_session();
        let original = session.state.mint_notebook_scope_with_lease(None).unwrap();
        let private = session.mint_isolated_scope();
        let _private = session.adopt_initial_notebook_scope(private).unwrap();
        let id = source_action(&mut session, &original, |session, _| {
            let entry = crate::session::prepared::tests::evaluated_publication_fixture(
                &mut session.state,
                "input",
                703,
            );
            let id = entry.id;
            session.state.bind_in(private, entry).unwrap();
            id
        });
        // Component state-machine fixture: production classification is issued
        // solely by the atomic private mount, whose native receipt is separate.
        session
            .hidden_host_bindings
            .insert(id, HiddenHostBinding::PrivateInput);
        let leases = session.state.acquire_binding_leases([id]);
        assert_eq!(leases.len(), 1);
        let public_key = session.state.compile_view_key_in(ScopeId::ROOT).unwrap();
        session.retire_binding_owner(id);
        assert!(session.state.bindings().get(id).is_some());
        assert_eq!(
            session.hidden_host_bindings.get(&id),
            Some(&HiddenHostBinding::PrivateInput)
        );
        session.prune_binding_metadata();
        assert!(session.hidden_host_bindings.contains_key(&id));
        assert!(session.state.compile_view_key_in(ScopeId::ROOT).as_ref() == Some(&public_key));
        let expired = session.state.release_binding_leases(leases);
        assert_eq!(expired.len(), 1);
        session.state.release_binding_roots(expired);
        assert!(session.state.bindings().get(id).is_none());
        session.prune_binding_metadata();
        assert!(!session.hidden_host_bindings.contains_key(&id));
        assert!(session.state.compile_view_key_in(ScopeId::ROOT).as_ref() == Some(&public_key));
    }

    #[test]
    fn inspection_capture_fences_visible_drift_and_foreign_sessions() {
        let (_root, mut session) = startup_session();
        let view = session.compile_view_in(ScopeId::ROOT).unwrap();
        assert!(session
            .capture_inspection_inputs(&view)
            .unwrap()
            .view()
            .reachable_values()
            .is_empty());
        let foreign_root = tempfile::tempdir().unwrap();
        let foreign_lib = SessionLib::open(
            SessionId(403),
            foreign_root.path(),
            ModuleEnv::standalone_default(),
        )
        .unwrap();
        let foreign =
            TestSession::unbootstrapped(frunk::HNil, EmptyOutput, 1024, Some(foreign_lib));
        assert!(matches!(
            foreign.capture_inspection_inputs(&view),
            Err(SessionError::StaleStagedDeclaration)
        ));
        let sibling = session.mint_isolated_scope();
        let mut value = crate::session::prepared::tests::rooted_publication_fixture(
            &mut session.state,
            "sibling",
            917,
        );
        value.value.identity.module = value.module.module_name();
        value.scope = sibling;
        session.state.bind_in(sibling, value).unwrap();
        assert!(session
            .capture_inspection_inputs(&view)
            .unwrap()
            .view()
            .reachable_values()
            .is_empty());
        let mut value = crate::session::prepared::tests::rooted_publication_fixture(
            &mut session.state,
            "visible",
            918,
        );
        value.value.identity.module = value.module.module_name();
        let hidden_id = value.id;
        session.state.bind(value).unwrap();
        assert!(matches!(
            session.capture_inspection_inputs(&view),
            Err(SessionError::StaleStagedDeclaration)
        ));
        session
            .hidden_host_bindings
            .insert(hidden_id, HiddenHostBinding::Generic);
        let normalized = session.compile_view_in(ScopeId::ROOT).unwrap();
        assert!(matches!(
            session.capture_inspection_inputs(&normalized),
            Err(SessionError::MissingRetainedValueInterface(_))
        ));
        let unhidden = session.state.compile_view_in(ScopeId::ROOT).unwrap();
        assert!(matches!(
            session.capture_inspection_inputs(&unhidden),
            Err(SessionError::StaleStagedDeclaration)
        ));
    }

    fn startup_code(fail: bool) -> TurnCode<'static> {
        startup_code_with_value(fail, None)
    }

    fn startup_code_with_value(fail: bool, value: Option<i64>) -> TurnCode<'static> {
        use tidepool_repr::execution_schema::{
            testing, Atom, CheckedLayout, ConstructorDecl, ConstructorId, ExprFrame, FieldLayout,
            Group, HeapBinding, HeapRhs, ResultContract, RuntimeRep, ScalarLiteral, ValueId,
            ValueRef,
        };
        let mut wire = testing::wire_program();
        wire.signatures[0].results = ResultContract::Returns(vec![RuntimeRep::LiftedRef]);
        let payload = if value.is_some() {
            ("I#", 1)
        } else {
            ("Unit", 0)
        };
        for (index, (name, fields)) in [("Done", 1), ("Suspended", 2), payload]
            .into_iter()
            .enumerate()
        {
            let module = if index < 2 {
                "Tidepool.Internal.Resume"
            } else if value.is_some() {
                "GHC.Types"
            } else {
                "Fixture"
            };
            let rep = if index == 2 && value.is_some() {
                RuntimeRep::Int(64)
            } else {
                RuntimeRep::LiftedRef
            };
            let mut identity = testing::identity(module, name);
            identity.namespace = "constructor".into();
            let mut family = testing::identity(
                module,
                if index < 2 {
                    "Settled"
                } else if value.is_some() {
                    "Int"
                } else {
                    "Unit"
                },
            );
            family.namespace = "type".into();
            wire.constructors.push(ConstructorDecl {
                identity: testing::constructor_identity(identity, family),
                host_id: DataConId(900 + index as u64),
                result_rep: RuntimeRep::LiftedRef,
                tag: if index == 1 { 2 } else { 1 },
                family_size: if index < 2 { 2 } else { 1 },
                field_reps: vec![rep.clone(); fields],
                strict_fields: vec![index == 2 && value.is_some(); fields],
                layout: CheckedLayout {
                    fields: (0..fields)
                        .map(|field| FieldLayout {
                            rep: rep.clone(),
                            offset: field as u32 * 8,
                        })
                        .collect(),
                    alignment: if fields == 0 { 1 } else { 8 },
                    payload_size: fields as u32 * 8,
                    root_mask: vec![matches!(rep, RuntimeRep::LiftedRef); fields],
                },
            });
        }
        wire.expressions.nodes = if fail {
            vec![ExprFrame::Enter {
                callee: Atom::Rubbish(RuntimeRep::LiftedRef),
                signature: tidepool_repr::execution_schema::SignatureId(0),
            }]
        } else {
            vec![
                ExprFrame::Construct {
                    constructor: ConstructorId(0),
                    fields: vec![Atom::Ref(ValueRef::Local(ValueId(1)))],
                },
                ExprFrame::Let {
                    bindings: Group::NonRecursive(HeapBinding {
                        id: ValueId(1),
                        rhs: HeapRhs::Constructor {
                            constructor: ConstructorId(2),
                            fields: value
                                .into_iter()
                                .map(|value| {
                                    Atom::Scalar(ScalarLiteral::Int {
                                        bits: 64,
                                        bytes: value.to_be_bytes().to_vec(),
                                    })
                                })
                                .collect(),
                        },
                    }),
                    body: 0,
                },
            ]
        };
        let Group::NonRecursive(top) = &mut wire.bindings[0] else {
            unreachable!()
        };
        let HeapRhs::Function { body, .. } = &mut top.binding.rhs else {
            unreachable!()
        };
        *body = if fail { 0 } else { 1 };
        let mut table = DataConTable::new();
        for constructor in &wire.constructors {
            table
                .insert_checked(tidepool_repr::DataCon {
                    identity: constructor.identity.clone(),
                    id: constructor.host_id,
                    name: constructor.identity.symbol.occurrence.clone(),
                    tag: constructor.tag,
                    rep_arity: constructor.field_reps.len() as u32,
                    field_bangs: vec![],
                    qualified_name: Some(format!(
                        "{}.{}",
                        constructor.identity.symbol.module, constructor.identity.symbol.occurrence
                    )),
                    type_name: constructor.identity.family.symbol.occurrence.clone(),
                })
                .expect("valid fixture metadata");
        }
        crate::session::turn::CompiledTurn::from_prepared(
            Arc::new(testing::prepare(wire).unwrap()),
            table,
            Default::default(),
            Vec::new(),
        )
        .unwrap()
        .into_code()
    }

    #[test]
    fn runtime_source_owner_keeps_binding_claim_through_close_and_unwind() {
        for unwind in [false, true] {
            let (_root, mut session) = startup_session();
            let scope = session.mint_isolated_scope_with_lease().unwrap();
            let mut value = source_action(&mut session, &scope, |session, _| {
                super::super::prepared::tests::rooted_publication_fixture(
                    &mut session.state,
                    "lazy",
                    870,
                )
            });
            value.scope = scope.scope();
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let _settled = session.with_source_compiler_transaction(scope.original_source().clone(), tidepool_toolchain::artifacts::CompileWorkload::Foreground, crate::CompilerTransactionCancellation::new(), None, |_| {}, |session, report| {
                    session.state.bind_replacing_decls_in(scope.scope(), vec![value], report).unwrap();
                    let fence = scope.source_admission().fence().unwrap();
                    assert_eq!(fence.pending_claims(), 1, "actual binding claim remains held inside its owner");
                    fence.reopen(scope.original_source()).unwrap();
                    if unwind { panic!("compiler action unwind"); }
                    // Synthetic aggregate uncertainty checks joined custody, not a GHC END fault.
                    report(crate::CompilerTransactionClose::Unconfirmed(tidepool_extract_cmd::CompilerTransactionCloseEvidence::new(tidepool_extract_cmd::CompilerTransactionCloseReason::Cancelled, tidepool_extract_cmd::CompilerTransactionRetirement::DaemonUnobserved { disconnect: None })));
                }).unwrap();
            }));
            assert_eq!(result.is_err(), unwind);
            let fence = scope.source_admission().fence().unwrap();
            assert_eq!(fence.pending_claims(), 1);
            assert_eq!(fence.unconfirmed_claims(), 1);
            assert!(matches!(
                fence.reopen(scope.original_source()),
                Err(super::super::SourceAdmissionError::Unconfirmed { .. })
            ));
        }
    }

    #[test]
    fn runtime_source_owner_retains_each_exact_scope_until_its_session_retires_it() {
        for shared_gate in [false, true] {
            let (_original_root, mut original) = startup_session();
            let (_recipient_root, mut recipient) = startup_session();
            let source = if shared_gate {
                recipient.mint_isolated_scope_with_lease().unwrap()
            } else {
                original.mint_isolated_scope_with_lease().unwrap()
            };
            let original_binding = (!shared_gate).then(|| {
                source_action(&mut original, &source, |session, report| {
                    let mut value = super::super::prepared::tests::rooted_publication_fixture(
                        &mut session.state,
                        "originalRetained",
                        872,
                    );
                    value.scope = source.scope();
                    let id = value.id;
                    session
                        .state
                        .bind_replacing_decls_in(source.scope(), vec![value], report)
                        .unwrap();
                    id
                })
            });
            let target = if shared_gate {
                let scope = recipient.state.mint_scope_from_lease(&source).unwrap();
                recipient.state.adopt_initial_notebook_scope(scope).unwrap()
            } else {
                recipient.mint_isolated_scope_with_lease().unwrap()
            };
            assert_eq!(
                source
                    .source_admission()
                    .same_owner(target.source_admission()),
                shared_gate
            );
            assert!(!Arc::ptr_eq(&source, &target));
            let target_scope = target.scope();
            let target_weak = Arc::downgrade(&target);
            let owner_weak = Arc::downgrade(recipient.state.admission_owner());
            let mut value = source_action(&mut recipient, &source, |session, _| {
                super::super::prepared::tests::rooted_publication_fixture(
                    &mut session.state,
                    "retained",
                    871,
                )
            });
            value.scope = target_scope;
            let binding_id = value.id;
            recipient.with_source_compiler_transaction(
                source.original_source().clone(), tidepool_toolchain::artifacts::CompileWorkload::Foreground,
                crate::CompilerTransactionCancellation::new(), None, |_| {},
                |session, report| {
                    session.state.bind_replacing_decls_in(target_scope, vec![value], report).unwrap();
                    // Injected aggregate uncertainty; not a physical GHC END fault.
                    report(crate::CompilerTransactionClose::Unconfirmed(tidepool_extract_cmd::CompilerTransactionCloseEvidence::new(
                        tidepool_extract_cmd::CompilerTransactionCloseReason::Cancelled,
                        tidepool_extract_cmd::CompilerTransactionRetirement::DaemonUnobserved { disconnect: None },
                    )));
                },
            ).unwrap();
            drop(target);
            let _next = recipient.mint_isolated_scope_with_lease().unwrap();
            assert!(
                target_weak.upgrade().is_some(),
                "unknown target custody survives public lease drop and actual reap"
            );
            assert!(recipient.state.scope_tree().is_live(target_scope));
            assert!(recipient.state.bindings().get(binding_id).is_some());
            let source_fence = source.source_admission().fence().unwrap();
            assert_eq!(source_fence.unconfirmed_claims(), 1);
            if let Some(original_binding) = original_binding {
                let original_scope = source.scope();
                let original_gate = source.source_admission().clone();
                let original_weak = Arc::downgrade(&source);
                drop(source);
                let _original_next = original.mint_isolated_scope_with_lease().unwrap();
                assert!(
                    original_weak.upgrade().is_some(),
                    "original A's own session retains its last public lease through its own reap"
                );
                assert!(original.state.scope_tree().is_live(original_scope));
                assert!(original.state.bindings().get(original_binding).is_some());
                original.state.retire_scope(original_scope);
                assert!(original_weak.upgrade().is_none());
                assert!(original.state.bindings().get(original_binding).is_none());
                assert!(
                    target_weak.upgrade().is_some(),
                    "retiring A does not release B's distinct uncertain custody"
                );
                assert!(recipient.state.bindings().get(binding_id).is_some());
                assert_eq!(
                    source_fence.unconfirmed_claims(),
                    1,
                    "explicit scope retirement does not certify the original END"
                );
                assert_eq!(
                    original_gate.fence().err(),
                    Some(super::super::SourceAdmissionError::Closed {
                        scope: original_scope,
                        phase: super::super::SourceAdmissionPhase::ScopeRetired
                    })
                );
                let target_gate = target_weak.upgrade().unwrap().source_admission().clone();
                let target_fence = target_gate.fence().unwrap();
                assert_eq!(
                    target_fence.unconfirmed_claims(),
                    1,
                    "explicit A retirement is not evidence of B END"
                );
                assert!(matches!(
                    target_weak
                        .upgrade()
                        .map(|lease| target_fence.reopen(lease.original_source())),
                    Some(Err(super::super::SourceAdmissionError::Unconfirmed { .. }))
                ));
                recipient.state.retire_scope(target_scope);
                assert!(target_weak.upgrade().is_none());
                assert!(recipient.state.bindings().get(binding_id).is_none());
                drop(_next);
                drop(recipient);
                assert!(owner_weak.upgrade().is_none());
                continue;
            }
            recipient.state.retire_scope(target_scope);
            assert!(
                target_weak.upgrade().is_none(),
                "explicit retirement releases only that exact target hold"
            );
            assert!(recipient.state.bindings().get(binding_id).is_none());
            assert!(source.validate_lexical_issuer().is_ok());
            assert!(matches!(
                source.source_admission().admit(),
                Err(super::super::SourceAdmissionError::Unconfirmed { count: 1, .. })
            ));
            assert!(matches!(
                source.source_admission().fence(),
                Err(super::super::SourceAdmissionError::Closed {
                    phase: super::super::SourceAdmissionPhase::Fenced { .. },
                    ..
                })
            ));
            drop(_next);
            drop(recipient);
            assert_eq!(source.validate_lexical_issuer().is_err(), shared_gate);
            drop(original);
            assert!(matches!(
                source.validate_lexical_issuer(),
                Err(super::super::SourceAdmissionError::StaleSourceLease)
            ));
            drop(source);
            assert!(
                owner_weak.upgrade().is_none(),
                "session teardown leaves no metadata self-cycle"
            );
        }
    }

    #[test]
    fn uncertain_descendant_retains_ancestor_in_its_own_session_after_child_teardown() {
        let (_original_root, mut original) = startup_session();
        let (_child_root, mut child_session) = startup_session();
        let ancestor = original.mint_isolated_scope_with_lease().unwrap();
        let ancestor_scope = ancestor.scope();
        let ancestor_weak = Arc::downgrade(&ancestor);
        let ancestor_binding = source_action(&mut original, &ancestor, |session, report| {
            let mut value = super::super::prepared::tests::rooted_publication_fixture(
                &mut session.state,
                "ancestorRetained",
                8874,
            );
            value.scope = ancestor_scope;
            let id = value.id;
            session
                .state
                .bind_replacing_decls_in(ancestor_scope, vec![value], report)
                .unwrap();
            id
        });
        let child = child_session
            .mint_notebook_scope_with_lease(Some(ancestor.clone()))
            .unwrap();
        let captured_scope = child_session.state.mint_scope_from_lease(&child).unwrap();
        let captured = child_session
            .adopt_initial_notebook_scope(captured_scope)
            .unwrap();
        assert!(!Arc::ptr_eq(&child, &captured));
        assert!(child
            .source_admission()
            .same_owner(captured.source_admission()));
        assert!(Arc::ptr_eq(&child.prerequisites()[0], &ancestor));
        assert!(Arc::ptr_eq(&captured.prerequisites()[0], &child));
        let value = source_action(&mut child_session, &child, |session, _| {
            let mut value = super::super::prepared::tests::rooted_publication_fixture(
                &mut session.state,
                "descendantRetained",
                8875,
            );
            value.scope = captured_scope;
            value
        });
        child_session
            .with_source_compiler_transaction(
                child.original_source().clone(),
                tidepool_toolchain::artifacts::CompileWorkload::Foreground,
                crate::CompilerTransactionCancellation::new(),
                None,
                |_| {},
                |session, report| {
                    session
                        .state
                        .bind_replacing_decls_in(captured_scope, vec![value], report)
                        .unwrap();
                    // Synthetic aggregate uncertainty tests exact lease custody;
                    // no physical GHC END-loss claim is made by this fixture.
                    report(crate::CompilerTransactionClose::Unconfirmed(
                        tidepool_extract_cmd::CompilerTransactionCloseEvidence::new(
                            tidepool_extract_cmd::CompilerTransactionCloseReason::Cancelled,
                            tidepool_extract_cmd::CompilerTransactionRetirement::DaemonUnobserved {
                                disconnect: None,
                            },
                        ),
                    ));
                },
            )
            .unwrap();
        let ancestor_fence = ancestor.source_admission().fence().unwrap();
        let child_fence = child.source_admission().fence().unwrap();
        assert_eq!(
            ancestor_fence.unconfirmed_claims(),
            1,
            "one gate claim despite overlapping lease chains"
        );
        assert_eq!(
            child_fence.unconfirmed_claims(),
            1,
            "distinct same-gate scopes retain separate custody"
        );
        drop((ancestor, captured, child));
        drop(child_session);
        let _next = original.mint_isolated_scope_with_lease().unwrap();
        assert!(
            ancestor_weak.upgrade().is_some(),
            "A must be retained by A, after C's entire session is gone"
        );
        assert!(original.state.scope_tree().is_live(ancestor_scope));
        assert!(original.state.bindings().get(ancestor_binding).is_some());
        original.state.retire_scope(ancestor_scope);
        assert!(ancestor_weak.upgrade().is_none());
        assert!(original.state.bindings().get(ancestor_binding).is_none());
        assert_eq!(
            ancestor_fence.unconfirmed_claims(),
            1,
            "retirement is not END confirmation"
        );
        assert_eq!(child_fence.unconfirmed_claims(), 1);
    }

    #[test]
    fn retiring_foreign_captured_scope_with_same_numeric_id_keeps_original_live() {
        let (_original_root, mut original) = startup_session();
        let (_recipient_root, mut recipient) = startup_session();
        let source = original.mint_isolated_scope_with_lease().unwrap();
        let original_binding = source_action(&mut original, &source, |session, report| {
            let mut value = super::super::prepared::tests::rooted_publication_fixture(
                &mut session.state,
                "foreignOriginal",
                873,
            );
            value.scope = source.scope();
            let id = value.id;
            session
                .state
                .bind_replacing_decls_in(source.scope(), vec![value], report)
                .unwrap();
            id
        });
        // Real capture uses the original source owner while minting recipient
        // placement; the numeric scope coincidence conveys no authority.
        let captured = source_action(&mut recipient, &source, |session, _| {
            let scope = session.state.mint_scope(ScopeId::ROOT).unwrap();
            session.state.adopt_initial_notebook_scope(scope).unwrap()
        });
        assert_eq!(captured.scope(), source.scope());
        assert!(captured
            .source_admission()
            .same_owner(source.source_admission()));
        let native_roots = original.state.persistent_roots_count();
        let recipient_binding = source_action(&mut recipient, &source, |session, report| {
            let mut value = super::super::prepared::tests::rooted_publication_fixture(
                &mut session.state,
                "foreignRecipient",
                874,
            );
            value.scope = captured.scope();
            let id = value.id;
            session
                .state
                .bind_replacing_decls_in(captured.scope(), vec![value], report)
                .unwrap();
            let fence = source.source_admission().fence().unwrap();
            assert_eq!(
                fence.pending_claims(),
                1,
                "distinct lexical owners sharing a gate earn only one gate claim"
            );
            fence.reopen(source.original_source()).unwrap();
            id
        });
        recipient.state.retire_scope(captured.scope());
        assert!(recipient.state.bindings().get(recipient_binding).is_none());
        assert!(original.state.bindings().get(original_binding).is_some());
        assert_eq!(original.state.persistent_roots_count(), native_roots);
        assert!(source.validate_lexical_issuer().is_ok());
        drop(
            source
                .source_admission()
                .admit()
                .expect("foreign retirement leaves original gate open"),
        );
        drop(recipient);
        assert!(captured.validate_lexical_issuer().is_err());
        assert!(source.validate_lexical_issuer().is_ok());
        assert!(original.state.scope_tree().is_live(source.scope()));
        assert!(original.state.bindings().get(original_binding).is_some());
        assert_eq!(original.state.persistent_roots_count(), native_roots);
        drop(
            source
                .source_admission()
                .admit()
                .expect("foreign session teardown leaves original gate open"),
        );
    }

    #[test]
    fn real_owner_transfer_refuses_stale_cell_source_under_unrelated_open_owner() {
        use crate::session::{
            PersistentSession, PublicManifestCommit, RecoveryPublicOwner, RecoveryRunAuthority,
            RecoverySuccessorAuthority,
        };
        use tracing_subscriber::prelude::*;

        struct Successor {
            run: Arc<crate::session::recovery_test_fixture::TestRunOwner>,
            predecessor: RecoveryPublicOwner,
            successor: RecoveryPublicOwner,
            session: SessionId,
            scope: ScopeId,
        }
        impl RecoverySuccessorAuthority for Successor {
            fn validate_successor(
                &self,
                root: &Path,
                predecessor: &RecoveryPublicOwner,
                successor: &RecoveryPublicOwner,
                session: SessionId,
                scope: ScopeId,
            ) -> std::io::Result<bool> {
                Ok(self.run.owns_run(root)?
                    && predecessor == &self.predecessor
                    && successor == &self.successor
                    && session == self.session
                    && scope == self.scope)
            }
        }
        #[derive(Clone, Default)]
        struct ProducerObservation {
            preparation: Arc<AtomicUsize>,
            requests: Arc<AtomicUsize>,
        }
        impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for ProducerObservation {
            fn on_new_span(
                &self,
                attrs: &tracing::span::Attributes<'_>,
                _: &tracing::span::Id,
                _: tracing_subscriber::layer::Context<'_, S>,
            ) {
                if attrs.metadata().name() == "cell_program.setup" {
                    self.preparation.fetch_add(1, Ordering::SeqCst);
                }
                if attrs.metadata().target() == "tidepool_extract_cmd::endpoint"
                    && attrs.metadata().name() == "compile_request"
                {
                    self.requests.fetch_add(1, Ordering::SeqCst);
                }
            }
        }
        tidepool_testing::eval_harness::require_extract();
        let durable = tempfile::tempdir().unwrap();
        let recovery =
            crate::session::recovery_test_fixture::RecoveryFixture::create(durable.path());
        let compiler = durable.path().join("compiler");
        let owner = |incarnation| {
            RecoveryPublicOwner::new(
                &tidepool_repr::ActorPath::parse("root/source-epoch").unwrap(),
                incarnation,
            )
            .unwrap()
        };
        let effects = tidepool_testing::effect_surface::TestEffectSurface::minimal(&[]).unwrap();
        let library = |id| {
            let mut lib = SessionLib::open(id, &compiler, ModuleEnv::standalone_default())
                .unwrap()
                .with_validation_include(effects.include_paths().to_vec());
            tidepool_testing::with_settlement(|report| recovery.attach_root(&mut lib, report))
                .unwrap();
            lib
        };
        let predecessor_epoch = {
            let mut producer = PersistentSession::new(Some(library(SessionId(4503))), 1024 * 1024);
            let public = producer.mint_isolated_scope();
            assert!(matches!(
                producer
                    .initialize_durable_public_scope(owner(1), public)
                    .unwrap(),
                PublicManifestCommit::Durable
            ));
            producer
                .public_visibility_snapshot_in(public)
                .unwrap()
                .epoch
        };
        let mut original = TestSession::unbootstrapped(
            frunk::HNil,
            EmptyOutput,
            1024 * 1024,
            Some(library(SessionId(4504))),
        );
        let source = original.mint_isolated_scope_with_lease().unwrap();
        let recipe = crate::session::world_cell_test_support::InputRecipe::capture(
            effects.preamble().to_owned(),
            effects.row().to_owned(),
            effects.include_paths().to_vec(),
        );
        crate::session::world_cell_test_support::bootstrap_world_for(
            &mut original,
            &recipe,
            &source,
        );
        let execution = Arc::new(
            crate::session::world_cell_test_support::source_action_with_original(
                &mut original,
                source.original_source().clone(),
                |session, _| session.begin_private_execution(source.scope()),
            )
            .unwrap(),
        );
        let admission = crate::session::world_cell_test_support::plan_fixture_cell_for(
            &mut original,
            &recipe,
            "_ <- pure ()",
            execution,
        )
        .unwrap();
        let (_recipient_root, mut recipient) = startup_session();
        let unrelated = recipient.mint_isolated_scope_with_lease().unwrap();
        let child = recipient
            .mint_notebook_scope_with_lease(Some(source.clone()))
            .unwrap();
        let mut registered = 0;
        child
            .with_open_source_admission(|| registered += 1)
            .unwrap();
        assert_eq!(registered, 1);
        let observation = ProducerObservation::default();
        let subscriber = tracing_subscriber::registry().with(observation.clone());
        tracing::subscriber::with_default(subscriber, || {
            let positive = source
                .with_source_compiler_transaction(
                    tidepool_toolchain::artifacts::CompileWorkload::Foreground,
                    crate::CompilerTransactionCancellation::new(),
                    None,
                    |_| {},
                    |transaction, report| {
                        super::super::turn::prepare_cell_program_admitted(
                            transaction,
                            admission.clone(),
                            report,
                        )
                    },
                )
                .unwrap();
            assert!(
                positive.action().is_ok(),
                "actual open A cell producer: {:?}",
                positive.action().as_ref().err()
            );
            assert!(
                matches!(positive.close(), crate::CompilerTransactionClose::Clean),
                "positive actual GHC producer must settle cleanly: {:?}",
                positive.close()
            );
            assert!(
                observation.preparation.load(Ordering::SeqCst) > 0,
                "positive control enters actual scratch/worker preparation"
            );
            assert!(observation.requests.load(Ordering::SeqCst) > 0);
            drop(positive);
            let before_preparation = observation.preparation.load(Ordering::SeqCst);
            let before_requests = observation.requests.load(Ordering::SeqCst);
            let original_before = original
                .public_visibility_snapshot_in(source.scope())
                .unwrap();
            original
                .seal_recovery_initialization_scope(source.scope())
                .unwrap();
            assert_eq!(original.public_visibility_snapshot_in(source.scope()).unwrap(), original_before,
                "sealing the fresh driver preserves its local visibility; it does not issue the durable predecessor");
            // Open the transaction while A is valid, then transfer before
            // this same transaction admits any compiler work.
            let stale = source
                .with_source_compiler_transaction(
                    tidepool_toolchain::artifacts::CompileWorkload::Foreground,
                    crate::CompilerTransactionCancellation::new(),
                    None,
                    |_| {},
                    |transaction, report| {
                        assert!(matches!(
                            original
                                .transfer_recovered_public_owner(
                                    &owner(1),
                                    owner(2),
                                    source.scope(),
                                    Arc::new(Successor {
                                        run: recovery.owner.clone(),
                                        predecessor: owner(1),
                                        successor: owner(2),
                                        session: SessionId(4504),
                                        scope: source.scope(),
                                    }),
                                )
                                .unwrap(),
                            PublicManifestCommit::Durable
                        ));
                        super::super::turn::prepare_cell_program_admitted(
                            transaction,
                            admission.clone(),
                            report,
                        )
                    },
                )
                .unwrap();
            assert!(matches!(
                stale
                    .action()
                    .as_ref()
                    .err()
                    .expect("transferred owner must refuse")
                    .cause,
                crate::session::CellCheckCause::SourceAdmission(
                    super::super::SourceAdmissionError::StaleSourceLease
                )
            ));
            assert!(matches!(
                stale.close(),
                crate::CompilerTransactionClose::NotStarted
            ));
            let transferred = original
                .public_visibility_snapshot_in(source.scope())
                .unwrap();
            assert_eq!(transferred.epoch, predecessor_epoch + 1);
            assert!(original.state.scope_tree().is_live(source.scope()));
            assert!(matches!(
                source.validate_lexical_issuer(),
                Err(super::super::SourceAdmissionError::StaleSourceLease)
            ));
            assert!(matches!(
                admission.source_lease().validate_lexical_issuer(),
                Err(super::super::SourceAdmissionError::StaleSourceLease)
            ));
            drop(admission.source_lease().source_admission().admit().expect(
                "real transfer invalidates the exact issuer even while its raw gate stays open",
            ));
            assert!(matches!(
                child.with_open_source_admission(|| registered += 1),
                Err(super::super::SourceAdmissionError::StaleSourceLease)
            ));
            assert_eq!(
                registered, 1,
                "actual transferred ancestor refuses before early registration"
            );
            assert!(matches!(
                child.admit_source(),
                Err(super::super::SourceAdmissionError::StaleSourceLease)
            ));
            assert!(
                recipient
                    .mint_notebook_scope_with_lease(Some(source.clone()))
                    .is_err(),
                "an open raw gate cannot reissue authority from a stale ancestor"
            );
            let before_native = recipient.residency();
            let before_table = recipient.state.session_table().clone();
            let before_public = recipient.public_visibility_snapshot_in(unrelated.scope());
            let refused = unrelated
                .with_source_compiler_transaction(
                    tidepool_toolchain::artifacts::CompileWorkload::Foreground,
                    crate::CompilerTransactionCancellation::new(),
                    None,
                    |_| {},
                    |transaction, report| {
                        super::super::turn::prepare_cell_program_admitted(
                            transaction,
                            admission,
                            report,
                        )
                    },
                )
                .unwrap();
            let failure = refused
                .action()
                .as_ref()
                .err()
                .expect("real transferred A must refuse under unrelated valid B");
            assert!(matches!(
                failure.cause,
                crate::session::CellCheckCause::SourceAdmission(
                    super::super::SourceAdmissionError::DifferentOriginalSource
                )
            ));
            assert!(matches!(
                refused.close(),
                crate::CompilerTransactionClose::NotStarted
            ));
            assert_eq!(
                observation.preparation.load(Ordering::SeqCst),
                before_preparation,
                "stale issuer refuses before scratch producer"
            );
            assert_eq!(
                observation.requests.load(Ordering::SeqCst),
                before_requests,
                "stale issuer starts no worker request"
            );
            assert_eq!(recipient.residency(), before_native);
            assert_eq!(recipient.state.session_table(), &before_table);
            assert_eq!(
                recipient.public_visibility_snapshot_in(unrelated.scope()),
                before_public
            );
            assert!(unrelated.validate_lexical_issuer().is_ok());
            drop(unrelated.source_admission().admit().unwrap());
            let entered = std::cell::Cell::new(false);
            let stale_entry = source.with_source_compiler_transaction(
                tidepool_toolchain::artifacts::CompileWorkload::Foreground,
                crate::CompilerTransactionCancellation::new(),
                None,
                |_| {},
                |_, _| entered.set(true),
            );
            assert!(matches!(
                stale_entry,
                Err(super::super::SourceAdmissionError::StaleSourceLease)
            ));
            assert!(!entered.get());
        });
    }

    fn source_action<T>(
        session: &mut TestSession,
        source: &Arc<super::super::RuntimeLexicalScopeLease>,
        action: impl FnOnce(&mut TestSession, &mut dyn FnMut(crate::CompilerTransactionClose)) -> T,
    ) -> T {
        session
            .with_source_compiler_transaction(
                source.original_source().clone(),
                tidepool_toolchain::artifacts::CompileWorkload::Foreground,
                crate::CompilerTransactionCancellation::new(),
                None,
                |_| {},
                action,
            )
            .unwrap()
            .into_outcome()
            .action
    }

    #[test]
    fn startup_requires_compiler_seal_before_native_install() {
        let code = startup_code(false);
        let compiled = crate::session::CompiledTurn::from_prepared(
            code.prepared_owner().clone(),
            code.table().clone(),
            Default::default(),
            code.sites().to_vec(),
        )
        .unwrap();
        let registry = Arc::new(ImageRegistry::new());
        assert!(matches!(
            crate::session::PreparedSourceEntry::prepare(Arc::new(compiled), registry.clone()),
            Err(ResidentError::UnsealedStartupEntry)
        ));
        assert_eq!(registry.misses(), 0);
    }

    #[test]
    fn startup_prepare_defers_authored_failure_until_consumption() {
        let (_root, mut session) = startup_session();
        let entry = session
            .prepare_startup_entry_installed(startup_code(true), StartupCompileIdentity::Fixture)
            .unwrap();
        assert!(
            session.parked.is_empty(),
            "preparation does not run an authored entry"
        );
        assert!(
            tidepool_testing::with_settlement(
                |settlement| session.run_startup_entry(entry, settlement)
            )
            .is_err(),
            "the original native entry fails when consumed"
        );
    }

    #[test]
    fn startup_accepts_public_epoch_activation_but_rejects_native_mutation() {
        let (_root, mut session) = startup_session();
        let entry = session
            .prepare_startup_entry_installed(startup_code(false), StartupCompileIdentity::Fixture)
            .unwrap();
        session.state.advance_public_visibility(ScopeId::ROOT);
        session
            .state
            .invalidate_execution_admissions_after_owner_transfer(1);
        session
            .state
            .require_prepared()
            .unwrap()
            .quiesce_and_collect_now()
            .unwrap();
        assert!(matches!(
            tidepool_testing::with_settlement(
                |settlement| session.run_startup_entry(entry, settlement)
            ),
            Ok(ResidentOutcome::Completed { .. })
        ));
        let entry = session
            .prepare_startup_entry_installed(startup_code(false), StartupCompileIdentity::Fixture)
            .unwrap();
        let binding = crate::session::prepared::tests::rooted_publication_fixture(
            &mut session.state,
            "new",
            401,
        );
        session.state.bind(binding).unwrap();
        assert!(matches!(
            tidepool_testing::with_settlement(
                |settlement| session.run_startup_entry(entry, settlement)
            ),
            Err(ResidentError::StaleStartupEntry)
        ));
    }

    #[test]
    fn startup_accepts_authenticated_nonzero_successor_transfer_without_native_remint() {
        use crate::session::{
            PublicManifestCommit, RecoveryPublicOwner, RecoveryRunAuthority,
            RecoverySuccessorAuthority,
        };

        struct Successor {
            run: Arc<crate::session::recovery_test_fixture::TestRunOwner>,
            predecessor: RecoveryPublicOwner,
            successor: RecoveryPublicOwner,
            session: SessionId,
            scope: ScopeId,
        }
        impl RecoverySuccessorAuthority for Successor {
            fn validate_successor(
                &self,
                root: &std::path::Path,
                predecessor: &RecoveryPublicOwner,
                successor: &RecoveryPublicOwner,
                session: SessionId,
                scope: ScopeId,
            ) -> std::io::Result<bool> {
                Ok(self.run.owns_run(root)?
                    && predecessor == &self.predecessor
                    && successor == &self.successor
                    && session == self.session
                    && scope == self.scope)
            }
        }

        tidepool_testing::eval_harness::require_extract();
        let durable = tempfile::tempdir().unwrap();
        let producer_source = durable.path().join("compiler");
        let recovery =
            crate::session::recovery_test_fixture::RecoveryFixture::create(durable.path());
        let run = recovery.owner.clone();
        let owner = |incarnation| {
            RecoveryPublicOwner::new(
                &tidepool_repr::ActorPath::parse("root/startup-transfer").unwrap(),
                incarnation,
            )
            .unwrap()
        };
        let library = |id, source: &std::path::Path| {
            let mut lib = SessionLib::open(id, source, ModuleEnv::standalone_default())
                .unwrap()
                .with_validation_include(vec![tidepool_testing::eval_harness::prelude_path()]);
            tidepool_testing::with_settlement(|settlement| {
                recovery.attach_root(&mut lib, settlement)
            })
            .unwrap();
            lib
        };
        let effects = tidepool_testing::effect_surface::TestEffectSurface::minimal(&[]).unwrap();
        let mut producer = recovery_world(
            library(SessionId(4501), &producer_source),
            &effects,
            Some(owner(1)),
        );
        let admission = begin_recovery_execution(&mut producer);
        complete_recovery_cell(
            &mut producer,
            &admission,
            include_str!("fixtures/recovery-original.hs"),
        );
        publish_recovery_world(&mut producer, &admission, owner(1));
        let published = producer
            .resident
            .public_visibility_snapshot_in(producer.source.scope())
            .unwrap();
        assert_ne!(published.declaration_tip, Generation(0));
        drop(producer);

        {
            let source = durable.path().join("compiler");
            let mut session = TestSession::unbootstrapped(
                frunk::HNil,
                EmptyOutput,
                1024 * 1024,
                Some(library(SessionId(4502), &source)),
            );
            let lease = session.mint_isolated_scope_with_lease().unwrap();
            let scope = lease.scope();
            session
                .set_run_context(SessionRunContext {
                    lexical_scope: scope,
                    ..SessionRunContext::ROOT
                })
                .unwrap();
            let (producer, _, _placement) =
                crate::session::prepared::tests::install_source_publication_fixture(
                    &mut session.state,
                    scope,
                );
            let entry = source_action(&mut session, &lease, |session, _| {
                session.prepare_startup_entry_installed(
                    startup_code(false),
                    StartupCompileIdentity::Fixture,
                )
            })
            .unwrap();
            let program = entry.program.unwrap();
            let original = session.public_visibility_snapshot_in(scope).unwrap();
            assert_eq!(original.declaration_tip, Generation(0));
            assert!(!original.source_instances.is_empty());
            session.seal_recovery_initialization_scope(scope).unwrap();
            let compiled = session.state.prepared().unwrap().codegen_totals();
            let commit = session
                .transfer_recovered_public_owner(
                    &owner(1),
                    owner(2),
                    scope,
                    Arc::new(Successor {
                        run: run.clone(),
                        predecessor: owner(1),
                        successor: owner(2),
                        session: SessionId(4502),
                        scope,
                    }),
                )
                .unwrap();
            assert!(matches!(commit, PublicManifestCommit::Durable));
            let transferred = session.public_visibility_snapshot_in(scope).unwrap();
            assert_eq!(transferred.declaration_tip, published.declaration_tip);
            assert_eq!(transferred.epoch, published.epoch + 1);
            assert_eq!(transferred.scope, original.scope);
            assert_eq!(
                transferred.machine_incarnation,
                original.machine_incarnation
            );
            assert_eq!(transferred.bindings, original.bindings);
            assert_eq!(transferred.source_instances, original.source_instances);
            assert_eq!(transferred.source_selection, original.source_selection);
            assert_eq!(session.state.prepared().unwrap().codegen_totals(), compiled);
            assert_eq!(entry.program, Some(program));
            let committed = recovery.state();
            session
                .state
                .require_prepared()
                .unwrap()
                .quiesce_and_collect_now()
                .unwrap();
            assert!(matches!(
                tidepool_testing::with_settlement(
                    |settlement| session.run_startup_entry(entry, settlement)
                ),
                Ok(ResidentOutcome::Completed { .. })
            ));
            assert_eq!(session.outstanding_custody(), 0);
            assert_eq!(recovery.state(), committed);
            assert!(!session.state.require_prepared().unwrap().unpin(program));
            session.state.require_prepared().unwrap().unpin(producer);
        }
    }

    #[test]
    fn startup_rejects_changed_original_source_inventory() {
        let (_root, mut session) = startup_session();
        let (producer, keys, _placement) =
            crate::session::prepared::tests::install_source_publication_fixture(
                &mut session.state,
                ScopeId::ROOT,
            );
        let entry = session
            .prepare_startup_entry_installed(startup_code(false), StartupCompileIdentity::Fixture)
            .unwrap();
        assert!(session
            .state
            .retire_failed_turn_source_instances(ScopeId::ROOT, &keys));
        assert!(matches!(
            tidepool_testing::with_settlement(
                |settlement| session.run_startup_entry(entry, settlement)
            ),
            Err(ResidentError::StaleStartupEntry)
        ));
        session.state.require_prepared().unwrap().unpin(producer);
    }

    #[test]
    fn startup_rejects_foreign_machine_scope_and_realm() {
        let (_root, mut session) = startup_session();
        let (_foreign_root, mut foreign) = startup_session();
        let entry = session
            .prepare_startup_entry_installed(startup_code(false), StartupCompileIdentity::Fixture)
            .unwrap();
        assert!(matches!(
            tidepool_testing::with_settlement(
                |settlement| foreign.run_startup_entry(entry, settlement)
            ),
            Err(ResidentError::ForeignCustody)
        ));
        session.settle_dropped_custody();
        let entry = session
            .prepare_startup_entry_installed(startup_code(false), StartupCompileIdentity::Fixture)
            .unwrap();
        session
            .set_run_context(SessionRunContext {
                resource_scope: RealmId::fresh(),
                ..SessionRunContext::ROOT
            })
            .unwrap();
        assert!(matches!(
            tidepool_testing::with_settlement(
                |settlement| session.run_startup_entry(entry, settlement)
            ),
            Err(ResidentError::StaleStartupEntry)
        ));
        session.set_run_context(SessionRunContext::ROOT).unwrap();
        session.settle_dropped_custody();
        let entry = session
            .prepare_startup_entry_installed(startup_code(false), StartupCompileIdentity::Fixture)
            .unwrap();
        let scope = session.mint_isolated_scope();
        session
            .set_run_context(SessionRunContext {
                lexical_scope: scope,
                ..SessionRunContext::ROOT
            })
            .unwrap();
        assert!(matches!(
            tidepool_testing::with_settlement(
                |settlement| session.run_startup_entry(entry, settlement)
            ),
            Err(ResidentError::StaleStartupEntry)
        ));
    }

    #[test]
    fn abandoned_startup_releases_original_install_pin() {
        let (_root, mut session) = startup_session();
        let source = session.mint_isolated_scope_with_lease().unwrap();
        let entry = source_action(&mut session, &source, |session, _| {
            session.prepare_startup_entry_installed(
                startup_code(false),
                StartupCompileIdentity::Fixture,
            )
        })
        .unwrap();
        assert_eq!(session.outstanding_custody(), 1);
        let program = entry.program.unwrap();
        drop(entry);
        assert_eq!(session.settle_dropped_custody(), 1);
        assert!(
            !session.state.require_prepared().unwrap().unpin(program),
            "the queued capsule already released its pin"
        );
    }

    #[test]
    fn startup_source_release_precedes_final_custody_notification() {
        for mode in 0..3 {
            let (_root, mut session) = startup_session();
            let lexical = session.mint_isolated_scope_with_lease().unwrap();
            let mut entry = source_action(&mut session, &lexical, |session, _| {
                session.prepare_startup_entry_installed(
                    startup_code(false),
                    StartupCompileIdentity::Fixture,
                )
            })
            .unwrap();
            let program = entry.program.unwrap();
            let source = lexical.original_source().clone();
            let released_source = Arc::downgrade(&source);
            let action: Box<dyn FnOnce() + Send> = if mode == 0 {
                Arc::make_mut(&mut entry.provenance)
                    .original_sources
                    .replace_origin(17, RuntimeSourceOrigin::Known(source));
                drop(lexical);
                Box::new(move || drop(entry))
            } else {
                let entry = PreparedSourceStartupEntry {
                    installation_scope: lexical,
                    original_source: source,
                    entry,
                };
                if mode == 1 {
                    Box::new(move || drop(entry))
                } else {
                    Box::new(move || {
                        let mut destination =
                            TestSession::unbootstrapped(frunk::HNil, EmptyOutput, 1024, None);
                        assert!(matches!(
                            tidepool_testing::with_settlement(|settlement| {
                                destination.run_source_startup_entry(entry, settlement)
                            }),
                            Err(ResidentError::StaleStartupEntry)
                        ));
                    })
                }
            };
            assert_eq!(session.outstanding_custody(), 1);
            assert!(released_source.upgrade().is_some());
            let (notification, observing) = std::sync::mpsc::sync_channel(0);
            let (checked, after_check) = std::sync::mpsc::sync_channel(0);
            let after_check = Mutex::new(after_check);
            session.set_custody_cleanup_notifier(Arc::new(move || {
                notification.send(()).unwrap();
                after_check
                    .lock()
                    .recv_timeout(std::time::Duration::from_secs(2))
                    .unwrap();
            }));
            let dropping = std::thread::spawn(action);
            observing
                .recv_timeout(std::time::Duration::from_secs(2))
                .unwrap();
            let source_released = released_source.upgrade().is_none();
            let queued_programs = session.custody_cleanup.startup_entries.lock().len();
            let outstanding = session.outstanding_custody();
            checked.send(()).unwrap();
            dropping.join().unwrap();
            assert!(
                source_released,
                "source release precedes notification, mode {mode}"
            );
            assert_eq!(
                queued_programs, 1,
                "native release is already queued, mode {mode}"
            );
            assert_eq!(outstanding, 0);
            assert!(
                !session.state.require_prepared().unwrap().unpin(program),
                "notification permits draining the original native install pin"
            );
        }
    }

    #[test]
    fn successor_transfer_retains_only_the_sealed_live_bootstrap_dependencies() {
        {
            let durable = tempfile::tempdir().unwrap();
            let recovery = RecoveryFixture::create(durable.path());
            persist_empty_public(&recovery, 4440);
            let run = recovery.owner.clone();
            let mut lib = SessionLib::open(
                SessionId(4441),
                recovery.store.path().parent().unwrap().join("compiler"),
                ModuleEnv::standalone_default(),
            )
            .unwrap();
            tidepool_testing::with_settlement(|settlement| {
                recovery.attach_root(&mut lib, settlement)
            })
            .unwrap();
            let mut session = PersistentSession::new(Some(lib), 1024 * 1024);
            let target = session.mint_isolated_scope();
            let (_, keys, _placement) =
                prepared::tests::install_source_publication_fixture(&mut session, target);
            assert!(!keys.is_empty());
            let snapshot = session.public_visibility_snapshot_in(target).unwrap();
            assert_eq!(snapshot.declaration_tip, Generation(0));
            assert!(snapshot.bindings.is_empty());
            let before = domain_state(session.lib());
            let transfer = |session: &mut PersistentSession, scope| {
                session.transfer_recovered_public_owner(
                    &owner(1),
                    owner(2),
                    scope,
                    Arc::new(TestSuccessor {
                        run: run.clone(),
                        session: SessionId(4441),
                        target: scope,
                    }),
                )
            };
            assert!(matches!(
                transfer(&mut session, target),
                Err(SessionError::InvalidRecoveryInitialization {
                    reason: RecoveryInitializationFailure::MissingSeal,
                    ..
                })
            ));
            assert_eq!(domain_state(session.lib()), before);
            session.seal_recovery_initialization_scope(target).unwrap();
            session.seal_recovery_initialization_scope(target).unwrap();
            let foreign = session.mint_isolated_scope();
            assert!(matches!(
                transfer(&mut session, foreign),
                Err(SessionError::InvalidRecoveryInitialization {
                    reason: RecoveryInitializationFailure::ForeignSeal,
                    ..
                })
            ));
            assert_eq!(domain_state(session.lib()), before);
            let outcome = transfer(&mut session, target).unwrap();
            assert!(matches!(outcome, PublicManifestCommit::Durable));
            let transferred = session.public_visibility_snapshot_in(target).unwrap();
            assert_eq!(transferred.source_instances, snapshot.source_instances);
            assert_eq!(
                transferred.machine_incarnation,
                snapshot.machine_incarnation
            );
            assert!(transferred.bindings.is_empty());
            assert_eq!(transferred.epoch, 2);
            let persisted = graph(session.lib());
            assert!(persisted
                .surface(&owner(2))
                .unwrap()
                .unwrap()
                .source_instances
                .is_empty());
            for lease in session
                .bindings()
                .source_instances_in(session.scope_tree(), target)
            {
                assert_eq!(
                    session
                        .prepared()
                        .unwrap()
                        .prepared_handle_of(lease.handle().raw()),
                    Some(lease.handle())
                );
            }
        }
    }

    #[test]
    fn successor_initialization_refuses_changed_or_released_native_dependencies() {
        for released in [false, true] {
            let durable = tempfile::tempdir().unwrap();
            let recovery = RecoveryFixture::create(durable.path());
            persist_empty_public(&recovery, 4442);
            let run = recovery.owner.clone();
            let mut lib = SessionLib::open(
                SessionId(4443),
                recovery.store.path().parent().unwrap().join("compiler"),
                ModuleEnv::standalone_default(),
            )
            .unwrap();
            tidepool_testing::with_settlement(|settlement| {
                recovery.attach_root(&mut lib, settlement)
            })
            .unwrap();
            let mut session = PersistentSession::new(Some(lib), 1024 * 1024);
            let target = session.mint_isolated_scope();
            let (_, keys, _placement) =
                prepared::tests::install_source_publication_fixture(&mut session, target);
            assert_eq!(
                session.public_visibility_snapshot_in(target).unwrap().epoch,
                1
            );
            session.seal_recovery_initialization_scope(target).unwrap();
            let reason = if released {
                let lease = session
                    .bindings()
                    .source_instances_in(session.scope_tree(), target)[0]
                    .clone();
                assert!(session.prepared_mut().unwrap().release(lease.handle()));
                RecoveryInitializationFailure::UnavailableNativeDependency
            } else {
                assert!(session.retire_fixture_source_subset(target, &keys[..1]));
                RecoveryInitializationFailure::ChangedNativeDependencies
            };
            let before = recovery.state();
            let visibility_before = session.public_visibility_snapshot_in(target).unwrap();
            assert!(matches!(
                session.transfer_recovered_public_owner(
                    &owner(1), owner(2), target,
                    Arc::new(TestSuccessor { run, session: SessionId(4443), target }),
                ),
                Err(SessionError::InvalidRecoveryInitialization { reason: actual, .. }) if actual == reason
            ));
            assert_eq!(recovery.state(), before);
            assert!(session.lib().durable_public_scopes.is_empty());
            assert_eq!(
                session.public_visibility_snapshot_in(target).unwrap(),
                visibility_before
            );
        }
    }

    #[test]
    fn startup_clone_unwind_releases_only_its_original_install_and_source_admission() {
        struct PanicCloneOutput;
        impl Clone for PanicCloneOutput {
            fn clone(&self) -> Self {
                panic!("startup output clone panic");
            }
        }
        impl OutputSink for PanicCloneOutput {
            fn drain(&self) -> Vec<String> {
                Vec::new()
            }
            fn snapshot(&self) -> Vec<String> {
                Vec::new()
            }
        }

        let root = tempfile::tempdir().unwrap();
        let lib =
            SessionLib::open(SessionId(403), root.path(), ModuleEnv::standalone_default()).unwrap();
        let mut session =
            ResidentSession::unbootstrapped(frunk::HNil, PanicCloneOutput, 1024 * 1024, Some(lib));
        let (prior, _, _placement) =
            crate::session::prepared::tests::install_source_publication_fixture(
                &mut session.state,
                ScopeId::ROOT,
            );
        let before = session
            .public_visibility_snapshot_in(ScopeId::ROOT)
            .unwrap();
        let (program, source_keys, _second_placement) =
            crate::session::prepared::tests::install_runtime_fixture_in(
                &mut session.state,
                ScopeId::ROOT,
                crate::session::prepared::tests::compile_source_publication_fixture(),
                "second",
            );
        assert_ne!(program, prior);
        assert!(!source_keys.is_empty());
        let installed_keys = source_keys.to_vec();
        // The native fixture issuer returns this exact install and admission
        // together; the test exercises capsule custody without compiler claims.
        let entry = PreparedStartupEntry {
            program: Some(program),
            source_keys,
            provenance: Arc::default(),
            admitted: session
                .public_visibility_snapshot_in(ScopeId::ROOT)
                .unwrap(),
            realm: RealmId::ROOT,
            cleanup: Arc::clone(&session.custody_cleanup),
            compile_identity: StartupCompileIdentity::Fixture,
            _lease: session.lease_bindings(&[]),
        };
        let unwind = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            tidepool_testing::with_settlement(|settlement| {
                session.run_startup_entry(entry, settlement)
            })
        }))
        .expect_err("output Clone panics before native execution");
        assert_eq!(
            unwind.downcast_ref::<&str>().copied(),
            Some("startup output clone panic")
        );
        assert!(session.state.is_bootstrapped());
        {
            let abandoned = session.custody_cleanup.startup_entries.lock();
            assert_eq!(abandoned.len(), 1);
            assert_eq!(abandoned[0].program, program);
            assert_eq!(abandoned[0].scope, ScopeId::ROOT);
            assert_eq!(abandoned[0].source_keys.to_vec(), installed_keys);
        }
        assert_eq!(session.settle_dropped_custody(), 1);
        assert_eq!(session.outstanding_custody(), 0);
        let after = session
            .public_visibility_snapshot_in(ScopeId::ROOT)
            .unwrap();
        assert_eq!(after.source_instances, before.source_instances);
        assert_eq!(after.source_selection, before.source_selection);
        assert!(session.parked_holes().is_empty());
        let engine = session.state.require_prepared().unwrap();
        assert!(
            !engine.unpin(program),
            "capsule cleanup released its install pin"
        );
        assert!(
            engine.unpin(prior),
            "the independent install retains its pin"
        );
    }

    #[test]
    fn invocation_cancel_scope_survives_bootstrap_and_restores_after_nested_panic() {
        let mut session = TestSession::unbootstrapped(frunk::HNil, EmptyOutput, 1024, None);
        let cancelled = Arc::new(AtomicBool::new(true));
        session.with_invocation_cancel(Arc::clone(&cancelled), |session| {
            session
                .state
                .install_prepared(
                    tidepool_repr::execution_schema::testing::prepare(
                        tidepool_repr::execution_schema::testing::wire_program(),
                    )
                    .unwrap(),
                    None,
                )
                .unwrap();
            assert!(session
                .state
                .require_prepared()
                .unwrap()
                .cancellation_requested(RealmId::ROOT));
            let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                session.with_invocation_cancel(Arc::new(AtomicBool::new(false)), |session| {
                    assert!(!session
                        .state
                        .require_prepared()
                        .unwrap()
                        .cancellation_requested(RealmId::ROOT));
                    panic!("nested invocation unwinds");
                });
            }));
            assert!(panic.is_err());
            assert!(session
                .state
                .require_prepared()
                .unwrap()
                .cancellation_requested(RealmId::ROOT));
        });
        assert!(!session
            .state
            .require_prepared()
            .unwrap()
            .cancellation_requested(RealmId::ROOT));
        assert!(cancelled.load(std::sync::atomic::Ordering::Relaxed));
    }

    fn parcel_image_field_wire() -> tidepool_repr::execution_schema::WireProgram {
        let mut wire = prepared::tests::producer_wire();
        let field = &mut wire.constructors[0];
        field.host_id = tidepool_repr::DataConId(981);
        field.identity.symbol.occurrence = "ImageField".into();
        field.identity.family.symbol.occurrence = "ImageField".into();
        wire
    }

    fn parcel_source_fixture() -> (
        TestSession,
        ResidentParcel,
        PreparedHandle,
        Vec<SymbolIdentity>,
    ) {
        parcel_source_fixture_in_unit(HOME_UNIT)
    }

    fn parcel_source_fixture_in_unit(
        unit: &str,
    ) -> (
        TestSession,
        ResidentParcel,
        PreparedHandle,
        Vec<SymbolIdentity>,
    ) {
        use tidepool_repr::execution_schema::{
            testing, Atom, ExprFrame, GlobalDecl, GlobalId, Group, HeapRhs, ResultContract,
            RuntimeRep, Signature, SignatureId, UpdatePolicy, ValueRef,
        };
        fn bind_fixture(
            source: &mut TestSession,
            source_lease: &Arc<super::super::RuntimeLexicalScopeLease>,
            name: &str,
            generation: u64,
            wire: tidepool_repr::execution_schema::WireProgram,
        ) -> PreparedHandle {
            let Group::NonRecursive(top) = &wire.bindings[0] else {
                unreachable!()
            };
            let binder = BoundBinder {
                name: name.into(),
                var_id: session_var_id(&top.identity.module, name),
                module: top.identity.module.clone(),
                tier: ValueTier::RetainOpaque,
                type_display: "Field".into(),
                root_head: None,
                host_authority: None,
            };
            let mut table = DataConTable::new();
            for constructor in &wire.constructors {
                table
                    .insert_checked(tidepool_repr::DataCon {
                        identity: constructor.identity.clone(),
                        id: constructor.host_id,
                        name: constructor.identity.symbol.occurrence.clone(),
                        tag: constructor.tag,
                        rep_arity: constructor.field_reps.len() as u32,
                        field_bangs: vec![],
                        qualified_name: Some(format!(
                            "{}.{}",
                            constructor.identity.symbol.module,
                            constructor.identity.symbol.occurrence
                        )),
                        type_name: constructor.identity.family.symbol.occurrence.clone(),
                    })
                    .unwrap();
            }
            let prepared = testing::prepare(wire).unwrap();
            let top = prepared.entry();
            let code = crate::session::turn::CompiledTurn::from_prepared(
                Arc::new(prepared),
                table,
                Default::default(),
                Vec::new(),
            )
            .unwrap()
            .into_code();
            source_action(source, source_lease, |source, report| {
                let admission = source
                    .admit_turn_code_in(ScopeId::ROOT, code, TurnInstallationAdmission::Compilation)
                    .unwrap();
                let provenance = source.provenance_for(&admission).unwrap();
                let installed = source
                    .install_admitted_turn(
                        admission,
                        TurnImageAcquisition::Compile,
                        provenance,
                        None,
                    )
                    .unwrap();
                let handle = crate::session::prepared::tests::retain_fixture_top(
                    &mut source.state,
                    installed.program,
                    top,
                );
                // Keep the original thunk and its complete import graph unforced.
                source
                    .bind_prepared(
                        ScopeId::ROOT,
                        Generation(generation),
                        &[(&binder, handle)],
                        PreparedBindingInstall::Turn(installed.program),
                        &installed.provenance,
                        report,
                    )
                    .unwrap();
                assert!(source
                    .state
                    .require_prepared()
                    .unwrap()
                    .unpin(installed.program));
                handle
            })
        }

        let mut source = TestSession::unbootstrapped(frunk::HNil, EmptyOutput, 1024, None);
        let source_lease = source.mint_isolated_scope_with_lease().unwrap();
        let mut identities = Vec::new();
        for (generation, name, mut wire) in [
            (481, "first", prepared::tests::producer_wire()),
            (482, "second", parcel_image_field_wire()),
        ] {
            let Group::NonRecursive(top) = &mut wire.bindings[0] else {
                unreachable!()
            };
            top.identity = testing::identity(
                &SessionModule::lib(Generation(generation)).module_name(),
                name,
            );
            top.identity.unit = unit.into();
            identities.push(top.identity.clone());
            bind_fixture(&mut source, &source_lease, name, generation, wire);
        }
        let mut wire = testing::wire_program();
        wire.signatures[0] = Signature {
            arguments: Vec::new(),
            results: ResultContract::Returns(vec![RuntimeRep::LiftedRef]),
        };
        wire.globals = identities
            .iter()
            .zip([481, 482])
            .map(|(identity, generation)| GlobalDecl {
                identity: identity.clone(),
                rep: RuntimeRep::LiftedRef,
                entry_signature: None,
                required_evaluated: false,
                required_generation: Some(generation),
            })
            .collect();
        wire.expressions.nodes[0] =
            ExprFrame::Return(vec![Atom::Ref(ValueRef::Global(GlobalId(0)))]);
        let Group::NonRecursive(top) = &mut wire.bindings[0] else {
            unreachable!()
        };
        top.identity = testing::identity("Parcel.Consumer", "payload");
        top.identity.unit = "main".into();
        top.binding.rhs = HeapRhs::Thunk {
            signature: SignatureId(0),
            update: UpdatePolicy::Memoize,
            captures: Vec::new(),
            body: 0,
        };
        let handle = bind_fixture(&mut source, &source_lease, "payload", 483, wire);
        let custody = source.retain_binding_custody("payload").unwrap().unwrap();
        let parcel = source.export_shared(&custody).unwrap();
        (source, parcel, handle, identities)
    }

    fn parcel_constructor_recipient(
        wire: tidepool_repr::execution_schema::WireProgram,
    ) -> (TestSession, Arc<super::super::RuntimeLexicalScopeLease>) {
        let mut session = TestSession::unbootstrapped(frunk::HNil, EmptyOutput, 1024, None);
        let lease = session.mint_isolated_scope_with_lease().unwrap();
        let program = tidepool_repr::execution_schema::testing::prepare(wire).unwrap();
        source_action(&mut session, &lease, |session, _| {
            session.state.install_prepared(program, None)
        })
        .unwrap();
        (session, lease)
    }

    #[test]
    fn parcel_constructor_admission_tracks_heap_and_image_owners() {
        let (mut source, code, _, _) = parcel_source_fixture();
        let lease = source.mint_isolated_scope_with_lease().unwrap();
        source_action(&mut source, &lease, |source, _| {
            let evaluated =
                prepared::tests::evaluated_publication_fixture(&mut source.state, "evaluated", 484);
            source.state.bind(evaluated)
        })
        .unwrap();
        let evaluated = source.retain_binding_custody("evaluated").unwrap().unwrap();
        let value = source.export_shared(&evaluated).unwrap();
        let field = prepared::tests::producer_wire().constructors.remove(0);
        let image_field = parcel_image_field_wire().constructors.remove(0);
        assert!(value.native.images().is_empty());
        assert!(matches!(value.native.constructors(), [row] if row.declaration == field));
        assert!(code
            .native
            .constructors()
            .iter()
            .all(|row| row.declaration != image_field));
        assert!(code.native.images().iter().any(|entry| entry
            .image
            .constructor_declarations()
            .any(|row| row == &image_field)));

        let (mut receiver, lease) =
            parcel_constructor_recipient(tidepool_repr::execution_schema::testing::wire_program());
        for (declaration, parcel) in [(field, value), (image_field, code)] {
            assert!(receiver.data_con_table().get(declaration.host_id).is_none());
            let _arrived = source_action(&mut receiver, &lease, |receiver, _| {
                receiver.import_parcel(parcel, RealmId::ROOT)
            })
            .unwrap();
            let row = receiver.data_con_table().get(declaration.host_id).unwrap();
            assert_eq!(row.identity, declaration.identity);
            assert_eq!(row.tag, declaration.tag);
            assert_eq!(row.rep_arity as usize, declaration.field_reps.len());
        }
    }

    #[test]
    fn parcel_constructor_conflict_preserves_recipient_state() {
        use tidepool_codegen::prepared_program::ExecutionError;
        use tidepool_repr::datacon_table::DataConCollision;
        use tidepool_repr::execution_schema::{Atom, ExprFrame, RuntimeRep, ScalarLiteral};

        let (mut source, original, _, _) = parcel_source_fixture();
        let binding = source.retain_binding_custody("payload").unwrap().unwrap();
        let repeated = source.export_shared(&binding).unwrap();
        let field = prepared::tests::producer_wire().constructors.remove(0);
        for (native_shape_conflict, parcel) in [(false, original), (true, repeated)] {
            let mut wire = prepared::tests::producer_wire();
            let row = &mut wire.constructors[0];
            if native_shape_conflict {
                // The host dispatch row agrees; the native field representation differs.
                row.field_reps[0] = RuntimeRep::Word(64);
                row.layout.fields[0].rep = RuntimeRep::Word(64);
                let ExprFrame::Construct { fields, .. } = &mut wire.expressions.nodes[0] else {
                    unreachable!()
                };
                fields[0] = Atom::Scalar(ScalarLiteral::Word {
                    bits: 64,
                    bytes: 99_u64.to_be_bytes().to_vec(),
                });
            } else {
                row.identity.symbol.occurrence = "OtherField".into();
            }
            let (mut receiver, lease) = parcel_constructor_recipient(wire);
            let table = receiver.data_con_table().clone();
            let residency = receiver.residency();
            let roots = receiver.value_handle_count();
            let revision = receiver.state.bindings().mutation_revision();
            assert!(table
                .get(parcel_image_field_wire().constructors[0].host_id)
                .is_none());
            let refusal = source_action(&mut receiver, &lease, |receiver, _| {
                receiver.import_parcel(parcel, RealmId::ROOT)
            })
            .unwrap_err();
            if native_shape_conflict {
                assert!(matches!(refusal,
                    ResidentError::Prepared(PreparedRuntimeError::Run(ExecutionError::DescriptorShape {
                        identity, existing_field_reps, incoming_field_reps,
                    })) if *identity == field.identity && existing_field_reps == [RuntimeRep::Word(64)]
                        && incoming_field_reps == field.field_reps));
            } else {
                assert!(matches!(refusal,
                    ResidentError::Prepared(PreparedRuntimeError::ConstructorMetadataCollision(
                        DataConCollision::Id { id, second, .. }
                    )) if id == field.host_id && second == field.identity));
            }
            assert_eq!(receiver.data_con_table(), &table);
            assert_eq!(receiver.residency(), residency);
            assert_eq!(receiver.value_handle_count(), roots);
            assert_eq!(receiver.state.bindings().mutation_revision(), revision);
        }
    }

    #[test]
    fn parcel_foreign_unit_library_spelling_keeps_native_identity_without_home_publication() {
        let (_source, parcel, _payload, identities) =
            parcel_source_fixture_in_unit("parcel-package");
        let mut destination = TestSession::unbootstrapped(frunk::HNil, EmptyOutput, 1024, None);
        let destination_lease = destination.mint_isolated_scope_with_lease().unwrap();
        let mut home = source_action(&mut destination, &destination_lease, |destination, _| {
            crate::session::prepared::tests::rooted_publication_fixture(
                &mut destination.state,
                "first",
                481,
            )
        });
        home.module = SessionModule::lib(Generation(481));
        home.value.identity = identities[0].clone();
        home.value.identity.unit = HOME_UNIT.into();
        home.id = SessionVarId::from_extract(session_var_id(
            &home.value.identity.module,
            &home.value.identity.occurrence,
        ));
        let home_id = home.id;
        let home_identity = home.value.identity.clone();
        let home_handle = home.value.handle;
        source_action(&mut destination, &destination_lease, |destination, _| {
            destination.state.bind(home)
        })
        .unwrap();
        assert_eq!(
            destination
                .state
                .prepared()
                .unwrap()
                .pending_parcel_import_identities(&parcel.native)
                .unwrap(),
            identities
        );
        let revision = destination.state.bindings().mutation_revision();
        let modules = destination.state.live_val_modules();
        let provenance = Arc::clone(&parcel.provenance);
        // The package and home symbols have the same module/occurrence and
        // therefore the same legacy VarId, but only the home unit owns a row.
        let custody = source_action(&mut destination, &destination_lease, |destination, _| {
            destination.import_parcel(parcel, RealmId(481))
        })
        .unwrap();
        assert_eq!(destination.state.bindings().mutation_revision(), revision);
        assert_eq!(destination.state.live_val_modules(), modules);
        let home = destination.state.bindings().get(home_id).unwrap();
        assert_eq!(home.value.identity, home_identity);
        assert_eq!(home.value.handle, home_handle);
        assert!(destination
            .state
            .bindings()
            .get(SessionVarId::from_extract(session_var_id(
                &identities[1].module,
                &identities[1].occurrence,
            )))
            .is_none());
        assert!(destination.state.binding_provenance_is_empty());
        let reexported = destination.export_shared(&custody).unwrap();
        let carried = reexported
            .native
            .images()
            .iter()
            .flat_map(|image| image.imports.iter().map(|(identity, _)| identity.clone()))
            .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(carried, identities.into_iter().collect());
        assert!(Arc::ptr_eq(&reexported.provenance, &provenance));
        drop(custody);
        destination.settle_dropped_custody();
    }

    #[test]
    fn parcel_binding_conflict_refuses_before_native_import_and_partial_visibility() {
        let (_source, parcel, _payload, identities) = parcel_source_fixture();
        let mut destination = TestSession::unbootstrapped(frunk::HNil, EmptyOutput, 1024, None);
        let destination_lease = destination.mint_isolated_scope_with_lease().unwrap();
        let mut existing = source_action(&mut destination, &destination_lease, |destination, _| {
            crate::session::prepared::tests::rooted_publication_fixture(
                &mut destination.state,
                "occupied",
                484,
            )
        });
        let id = parcel_library_binding(&identities[1]).unwrap().id;
        existing.id = id;
        let handle = existing.value.handle;
        source_action(&mut destination, &destination_lease, |destination, _| {
            destination.state.bind(existing)
        })
        .unwrap();
        assert_eq!(
            destination
                .state
                .prepared()
                .unwrap()
                .pending_parcel_import_identities(&parcel.native)
                .unwrap(),
            identities
        );
        let residency = destination.residency();
        let revision = destination.state.bindings().mutation_revision();
        let modules = destination.state.live_val_modules();
        let imported = source_action(&mut destination, &destination_lease, |destination, _| {
            destination.import_parcel(parcel, RealmId(481))
        });
        assert!(matches!(imported,
            Err(ResidentError::Session(SessionError::InvalidBindingIdentity(error))) if error.id == id));
        assert_eq!(destination.residency(), residency);
        assert_eq!(destination.state.bindings().mutation_revision(), revision);
        assert_eq!(destination.state.live_val_modules(), modules);
        assert!(destination
            .state
            .bindings()
            .get(parcel_library_binding(&identities[0]).unwrap().id)
            .is_none());
        assert_eq!(
            destination
                .state
                .prepared()
                .unwrap()
                .prepared_handle_of(handle.raw()),
            Some(handle)
        );
    }

    #[test]
    fn parcel_imported_binding_handles_survive_caller_realm_and_repeat_import() {
        let (mut source, parcel, _payload, identities) = parcel_source_fixture();
        let mut destination = TestSession::unbootstrapped(frunk::HNil, EmptyOutput, 1024, None);
        let destination_lease = destination.mint_isolated_scope_with_lease().unwrap();
        let bootstrap = source_action(&mut destination, &destination_lease, |destination, _| {
            crate::session::prepared::tests::rooted_publication_fixture(
                &mut destination.state,
                "bootstrap",
                485,
            )
        });
        source_action(&mut destination, &destination_lease, |destination, _| {
            destination.state.bind(bootstrap)
        })
        .unwrap();
        let owner = RealmId(481);
        let provenance = Arc::clone(&parcel.provenance);
        let custody = source_action(&mut destination, &destination_lease, |destination, _| {
            destination.import_parcel(parcel, owner)
        })
        .unwrap();
        let revision = destination.state.bindings().mutation_revision();
        let source_custody = source.retain_binding_custody("payload").unwrap().unwrap();
        let repeated = source.export_shared(&source_custody).unwrap();
        assert!(destination
            .state
            .prepared()
            .unwrap()
            .pending_parcel_import_identities(&repeated.native)
            .unwrap()
            .is_empty());
        let repeated_custody =
            source_action(&mut destination, &destination_lease, |destination, _| {
                destination.import_parcel(repeated, owner)
            })
            .unwrap();
        assert_eq!(destination.state.bindings().mutation_revision(), revision);
        destination.close_realm(owner);
        for identity in &identities {
            let entry = destination
                .state
                .bindings()
                .get(parcel_library_binding(identity).unwrap().id)
                .unwrap();
            let handle = entry.value.handle;
            let imported_id = entry.id;
            let binding = destination
                .retain_binding_custody_in(ScopeId::ROOT, &identity.occurrence, imported_id)
                .unwrap()
                .unwrap();
            assert!(
                Arc::ptr_eq(&binding.provenance, &provenance),
                "imported binding capture retains the original carrier"
            );
            let exported = destination.export_shared(&binding).unwrap();
            let mut third = TestSession::unbootstrapped(frunk::HNil, EmptyOutput, 1024, None);
            let third_lease = third.mint_isolated_scope_with_lease().unwrap();
            let bootstrap = source_action(&mut third, &third_lease, |third, _| {
                crate::session::prepared::tests::rooted_publication_fixture(
                    &mut third.state,
                    "bootstrap",
                    486,
                )
            });
            source_action(&mut third, &third_lease, |third, _| {
                third.state.bind(bootstrap)
            })
            .unwrap();
            let arrived = source_action(&mut third, &third_lease, |third, _| {
                third.import_parcel(exported, RealmId::ROOT)
            })
            .unwrap();
            assert!(
                Arc::ptr_eq(&arrived.provenance, &provenance),
                "binding re-export to a third machine cannot replace its provenance"
            );
            drop(arrived);
            third.settle_dropped_custody();
            assert_eq!(
                &destination
                    .state
                    .bindings()
                    .get(imported_id)
                    .unwrap()
                    .value
                    .identity,
                identity
            );
            assert_eq!(
                destination
                    .state
                    .prepared()
                    .unwrap()
                    .prepared_handle_of(handle.raw()),
                Some(handle)
            );
            // Trace the still-live copied closure after realm collection.
            destination
                .state
                .prepared_mut()
                .unwrap()
                .export_parcel(handle.raw())
                .unwrap();
        }
        drop(custody);
        drop(repeated_custody);
        destination.settle_dropped_custody();
        for identity in identities {
            assert!(destination
                .state
                .bindings()
                .get(parcel_library_binding(&identity).unwrap().id)
                .is_some());
        }
    }

    #[test]
    fn certified_authored_capture_freeze_join_preserves_original_domains() {
        use tidepool_codegen::prepared_program::{
            PendingGroupInventory, SourceBinder, SourceGroupOutline,
        };
        use tidepool_toolchain::artifacts::PhysicalNativeGroup;
        use tidepool_toolchain::certified_products::{
            certify_inherited_products, CertificationError, InheritedProductInput,
            InputDecisionRefusal, PendingImportOwner,
        };
        use tidepool_toolchain::linked_native::NativeCodeGrant;
        use tidepool_toolchain::recovery_artifacts::{
            materialize_certified_products, verify_materialized_ref,
        };

        tidepool_testing::eval_harness::require_extract();
        let root = tempfile::tempdir().unwrap();
        let mut lib = SessionLib::open(
            SessionId(4487),
            root.path(),
            ModuleEnv::standalone_default(),
        )
        .unwrap()
        .with_validation_include(vec![tidepool_testing::eval_harness::prelude_path()]);
        let recovery = crate::session::recovery_test_fixture::RecoveryFixture::create(root.path());
        tidepool_testing::with_settlement(|settlement| recovery.attach_root(&mut lib, settlement))
            .unwrap();
        let owner = super::super::RecoveryPublicOwner::new(
            &tidepool_repr::ActorPath::parse("root/certified-domain").unwrap(),
            1,
        )
        .unwrap();
        let effects = tidepool_testing::effect_surface::TestEffectSurface::minimal(&[]).unwrap();
        let mut world = recovery_world(lib, &effects, Some(owner.clone()));
        let public = world.source.scope();
        let d = begin_recovery_execution(&mut world);
        let (d_generation, _, _) = complete_recovery_cell(
            &mut world,
            &d,
            "d :: Int -> Int\nd x = x + 41\n{-# NOINLINE d #-}",
        );
        let original_d = world
            .resident
            .state
            .lib()
            .log
            .certified_authored_arc_at(d_generation)
            .unwrap();
        let d_owner = original_d.product().owner().clone();
        publish_recovery_world(&mut world, &d, owner.clone());
        let public_before = world
            .resident
            .state
            .bindings()
            .source_domain_selection_in(world.resident.state.scope_tree(), public)
            .unwrap();
        let public_d = public_before
            .domain_for_owner(public_before.current(), &d_owner)
            .unwrap();
        let e = begin_recovery_execution(&mut world);
        let captured = world
            .resident
            .state
            .bindings()
            .source_domain_selection_in(world.resident.state.scope_tree(), e.private_scope())
            .unwrap();
        assert!(
            captured.inherited().is_empty(),
            "D has no native instance at capture"
        );
        assert!(world.resident.state.prepared().is_none());
        // Private execution captures a fresh binding tip and continues the
        // admitted source domain. Publishing E freezes its own domain graph.
        assert_ne!(
            world.resident.state.binding_tip_id(e.private_scope()),
            world.resident.state.binding_tip_id(public),
        );
        assert_eq!(captured.current(), public_before.current());
        assert_eq!(
            captured
                .domain_for_owner(captured.current(), &d_owner)
                .unwrap(),
            public_d
        );
        let (e_generation, _, _) = complete_recovery_cell(
            &mut world,
            &e,
            "e :: Int -> Int\ne x = d x + 1\n{-# NOINLINE e #-}",
        );
        let original_e = world
            .resident
            .state
            .lib()
            .log
            .certified_authored_arc_at(e_generation)
            .unwrap();
        let e_owner = original_e.product().owner().clone();
        let captured_d = original_e
            .recovery_products()
            .into_iter()
            .find(|p| p.owner() == &d_owner)
            .unwrap();
        assert_eq!(
            captured_d,
            *original_d.product(),
            "capture preserves full immutable original D"
        );
        publish_recovery_world(&mut world, &e, owner);
        let session = &mut world.resident;
        session.retire_scope(d.private_scope());
        session.retire_scope(e.private_scope());
        let selection = session
            .state
            .bindings()
            .source_domain_selection_in(session.state.scope_tree(), public)
            .unwrap();
        assert_eq!(
            selection
                .domain_for_owner(selection.current(), &d_owner)
                .unwrap(),
            public_d
        );
        let public_e = selection
            .domain_for_owner(selection.current(), &e_owner)
            .unwrap();
        let nested_d = selection.domain_for_owner(public_e, &d_owner).unwrap();
        assert_ne!(
            nested_d, public_d,
            "E retains its captured D domain after both origins retire"
        );
        assert!(selection.inherited().is_empty());

        // Verified bytes prove custody. They cannot select a continuation's
        // exact OriginalBinding on behalf of the next checked cell.
        let view = session.state.compile_view_in(public).unwrap();
        let context = view.exact_declaration_context().unwrap();
        let products = context.recovery_products();
        assert!(products.iter().any(|p| p == original_d.product()));
        assert!(products.iter().any(|p| p == original_e.product()));
        let scratch = tempfile::tempdir().unwrap();
        let references = materialize_certified_products(
            scratch.path(),
            context.toolchain_identity_sha256(),
            &products,
        )
        .unwrap();
        let artifacts = references
            .iter()
            .map(|r| verify_materialized_ref(scratch.path(), r).unwrap())
            .collect::<Vec<_>>();
        let inputs = artifacts
            .iter()
            .map(|artifact| InheritedProductInput { artifact })
            .collect::<Vec<_>>();
        assert!(matches!(
            certify_inherited_products(&inputs, &[]),
            Err(CertificationError::InputDecision {
                reason: InputDecisionRefusal::MissingContinuationOwner,
                ..
            })
        ));

        // Ask the actual continuation to select both originals before any
        // native installation. Check each physical grant against its issuer.
        let late = begin_recovery_execution(&mut world);
        let admission = super::world_cell_test_support::plan_fixture_cell_for(
            &mut world.resident,
            &world.recipe,
            "let late = d (e (1 :: Int))",
            late.clone(),
        )
        .unwrap();
        let (_, checked) = tidepool_testing::with_settlement(|report| {
            crate::session::turn::compile_cell_program_admitted(admission, report)
        })
        .unwrap();
        let [item] = checked.program().items() else {
            panic!("one checked binding must select both originals");
        };
        let selected = item
            .native_products()
            .unwrap()
            .native_source_products()
            .unwrap();
        let linked = selected.linked_native_target().unwrap();
        let d_source = original_d.native_source_selection().unwrap();
        let e_source = original_e.native_source_selection().unwrap();
        let mut groups = Vec::new();
        for acquired in linked.acquired() {
            let NativeCodeGrant::Home { product, .. } = acquired.grant() else {
                continue;
            };
            let expected = if product.owner() == &d_owner {
                &d_source
            } else if product.owner() == &e_owner {
                &e_source
            } else {
                continue;
            };
            let PhysicalNativeGroup::Historical(group) =
                selected.physical_group_for(linked, &acquired).unwrap()
            else {
                panic!("a continuation must retain the published physical group");
            };
            assert!(expected.admits(&group));
            groups.push(Arc::clone(product));
        }
        let session = &mut world.resident;
        assert!(session.residency().is_none());
        let binder = |owner: &tidepool_repr::execution_schema::CachedHomeOwner,
                      occurrence: &str| {
            let identity = groups
                .iter()
                .filter(|g| g.owner() == owner)
                .flat_map(|g| g.group().binders())
                .find(|b| b.occurrence == occurrence)
                .unwrap()
                .clone();
            SourceBinder {
                version: owner.module_version.clone(),
                binder: identity,
            }
        };
        let d_root = binder(&d_owner, "d");
        let e_root = binder(&e_owner, "e");
        let outlines = groups
            .iter()
            .map(|g| {
                let imports = g
                    .imports()
                    .iter()
                    .filter_map(|i| match i {
                        PendingImportOwner::Source { owner, binder, .. } => Some(SourceBinder {
                            version: owner.module_version.clone(),
                            binder: binder.clone(),
                        }),
                        _ => None,
                    })
                    .collect();
                SourceGroupOutline::from_projected(g.owner().clone(), g.group(), imports).unwrap()
            })
            .collect();
        let (demanded, inherited, roots) = PendingGroupInventory::new(outlines)
            .unwrap()
            .seal_in_domains([d_root.clone(), e_root.clone()], &selection)
            .unwrap()
            .into_parts();
        assert!(inherited.is_empty());
        assert_eq!(roots[&d_root].domain, public_d);
        assert_eq!(roots[&e_root].domain, public_e);
        let d_demands = demanded
            .iter()
            .filter(|g| g.owner() == &d_owner)
            .collect::<Vec<_>>();
        assert!(d_demands.iter().any(|g| g.domain() == public_d));
        assert!(
            d_demands.iter().any(|g| g.domain() == nested_d),
            "late E demand traverses its captured D, not ambient public D; demanded={:?}; E imports={:?}",
            demanded.iter().map(|g| (&g.owner().module, g.original_ordinal(), g.domain())).collect::<Vec<_>>(),
            groups.iter().filter(|g| g.owner() == &e_owner).map(|g| (g.group().binders(), g.imports())).collect::<Vec<_>>()
        );
        drop(checked);
        session.retire_scope(late.private_scope());
        session.retire_scope(public);
        assert_eq!(session.persistent_roots_count(), 0);
        assert!(session.residency().is_none());
    }

    #[test]
    fn native_binding_identity_conflicts_refuse_before_install_and_snapshot() {
        use tidepool_repr::execution_schema::testing;

        let root = tempfile::tempdir().unwrap();
        let lib =
            SessionLib::open(SessionId(407), root.path(), ModuleEnv::standalone_default()).unwrap();
        let mut session = TestSession::unbootstrapped(frunk::HNil, EmptyOutput, 1024, Some(lib));
        let entry = crate::session::prepared::tests::rooted_publication_fixture(
            &mut session.state,
            "existing",
            407,
        );
        let id = entry.id;
        session.state.bind(entry).unwrap();
        let before = session
            .state
            .public_visibility_snapshot_in(ScopeId::ROOT)
            .unwrap();
        let residency = session.residency();
        let roots = session.state.persistent_roots_count();
        let table = session.state.session_table().clone();
        let prepared = testing::prepare(testing::wire_program()).unwrap();
        let code = crate::session::turn::CompiledTurn::from_prepared(
            Arc::new(prepared),
            table.clone(),
            Default::default(),
            Vec::new(),
        )
        .unwrap()
        .into_code();
        let occupied = BoundBinder {
            name: "replacement".into(),
            var_id: id.raw(),
            module: SessionModule::val(Generation(408)).module_name(),
            tier: ValueTier::RetainOpaque,
            type_display: "Int".into(),
            root_head: None,
            host_authority: None,
        };
        let fresh = BoundBinder {
            name: "fresh".into(),
            var_id: 408,
            ..occupied.clone()
        };
        assert!(matches!(
            tidepool_testing::with_settlement(|settlement| session.run_projected_bind_with_sites("projected", code.clone(), &[fresh, occupied.clone()], Generation(408), settlement)),
            Err(ResidentError::Session(SessionError::InvalidBindingIdentity(error))) if error.id == id
        ));
        assert!(matches!(
            tidepool_testing::with_settlement(|settlement| session.run_bind_with_sites("replacement", code.clone(), &occupied, Generation(408), settlement)),
            Err(ResidentError::Session(SessionError::InvalidBindingIdentity(error))) if error.id == id
        ));
        assert_eq!(session.residency(), residency);
        assert_eq!(session.state.persistent_roots_count(), roots);
        assert_eq!(session.state.session_table(), &table);
        assert_eq!(
            session
                .state
                .public_visibility_snapshot_in(ScopeId::ROOT)
                .unwrap(),
            before
        );
    }

    #[test]
    fn unsupported_checked_routes_refuse_before_native_install_and_prefix_settlement() {
        use crate::session::turn::{
            compile_cell_program_admitted, consume_cell_program_item, TemplateSelector,
        };
        use crate::session::{
            resident_cell_check_template, resident_workbench_templates, TurnResult,
        };
        use tidepool_testing::effect_surface::TestEffectSurface;
        use tidepool_toolchain::checked_cell::CellRecipe;

        tidepool_testing::eval_harness::require_extract();
        let root = tempfile::tempdir().unwrap();
        let effects = TestEffectSurface::minimal(&[]).unwrap();
        let mut lib =
            SessionLib::open(SessionId(993), root.path(), ModuleEnv::standalone_default())
                .unwrap()
                .with_validation_include(effects.include_paths().to_vec());
        let recovery = crate::session::recovery_test_fixture::RecoveryFixture::create(root.path());
        tidepool_testing::with_settlement(|settlement| recovery.attach_root(&mut lib, settlement))
            .unwrap();
        let mut session = TestSession::unbootstrapped(frunk::HNil, EmptyOutput, 1024, Some(lib));
        let public_source = session.mint_notebook_scope_with_lease(None).unwrap();
        let recipe = crate::session::world_cell_test_support::InputRecipe::capture(
            effects.preamble().to_owned(),
            effects.row().to_owned(),
            effects.include_paths().to_vec(),
        );
        crate::session::world_cell_test_support::bootstrap_world_for(
            &mut session,
            &recipe,
            &public_source,
        );
        let private = Arc::new(
            crate::session::world_cell_test_support::source_action_with_original(
                &mut session,
                public_source.original_source().clone(),
                |session, _| session.begin_private_execution(public_source.scope()),
            )
            .unwrap(),
        );
        let original_source = private.original_source().unwrap();
        let scope = private.private_scope();
        session.run_context.lexical_scope = scope;
        let view = session.state.compile_view_in(scope).unwrap();
        let imports = view.turn_imports(&super::super::SourceImports::new());
        let template = resident_cell_check_template(effects.preamble(), effects.row(), &imports);
        let templates = resident_workbench_templates(effects.preamble(), effects.row(), &imports);
        let source = "let page = (42 :: Int)";
        let injected = view.injected_module_names();
        let specification = CellRecipe::new(
            source.to_string(),
            template.clone(),
            templates
                .iter()
                .map(|template| {
                    let kind = match template.kind {
                        TemplateSelector::Decl => "decl",
                        TemplateSelector::Bind => "bind",
                        TemplateSelector::BindDiscard => "binddiscard",
                        TemplateSelector::Expr => "expr",
                    };
                    (kind.to_owned(), template.source.clone())
                })
                .collect(),
            injected.clone(),
        )
        .unwrap();
        let admission = crate::session::world_cell_test_support::plan_fixture_specification_for(
            &mut session,
            crate::session::world_cell_test_support::world_recipe(&specification),
            private,
        )
        .unwrap();
        let (checked, program) = tidepool_testing::with_settlement(|settlement| {
            compile_cell_program_admitted(admission.clone(), settlement)
        })
        .unwrap();
        let item = checked.checked_item(0).unwrap();
        let prefix = session.begin_cell_program(program).unwrap().unwrap();
        let item_admission = crate::session::world_cell_test_support::source_action_with_original(
            &mut session,
            original_source.clone(),
            |session, _| session.admit_checked_item(prefix.clone(), item),
        )
        .unwrap();
        let generation = item_admission.value_generation().unwrap();
        let TurnResult::Bind {
            bound, compiled, ..
        } = consume_cell_program_item(item_admission.clone()).unwrap()
        else {
            panic!("expected compiler-owned binders");
        };
        let page = bound.iter().find(|binder| binder.name == "page").unwrap();
        let code = compiled.into_code();
        assert!(code
            .certification
            .as_ref()
            .as_ref()
            .unwrap()
            .checked_execution()
            .is_some());
        let before = session.state.public_visibility_snapshot_in(scope).unwrap();
        let before_view = session
            .state
            .compile_view_in(scope)
            .unwrap()
            .admission_digest();
        let before_table = session.state.session_table().clone();
        let before_prefix = prefix.snapshot();

        assert!(matches!(
            HostCarrier::from_checked(
                item_admission.clone(),
                page.clone(),
                code.clone(),
                HostBindingType::JSON_VALUE,
                session
                    .checked_step(&prefix, item_admission.item())
                    .unwrap(),
            ),
            Err(ResidentError::UnsupportedCheckedTurn)
        ));

        assert!(matches!(
            tidepool_testing::with_settlement(|settlement| session.mount_json_binding_in(
                scope,
                page,
                generation,
                code.clone(),
                &serde_json::Value::Null,
                settlement
            )),
            Err(ResidentError::UnsupportedCheckedTurn)
        ));
        assert!(matches!(
            tidepool_testing::with_settlement(|settlement| session.mount_text_binding_in(
                scope,
                page,
                generation,
                code.clone(),
                "host value",
                settlement
            )),
            Err(ResidentError::UnsupportedCheckedTurn)
        ));
        assert!(matches!(
            tidepool_testing::with_settlement(|settlement| session.mount_typed_binding_in(
                scope,
                page,
                generation,
                code.clone(),
                HostBindingType::TEXT,
                &(),
                settlement
            )),
            Err(ResidentError::UnsupportedCheckedTurn)
        ));
        assert!(matches!(
            tidepool_testing::with_settlement(|settlement| session.mount_host_value_in(
                scope,
                page,
                generation,
                code.clone(),
                |_, _, _| panic!("unsupported checked recipe must not build a host value"),
                settlement
            )),
            Err(ResidentError::UnsupportedCheckedTurn)
        ));
        assert!(matches!(
            HostCarrier::from_compiled(page, code.clone(), HostBindingType::TEXT),
            Err(ResidentError::UnsupportedCheckedTurn)
        ));
        assert!(
            !session.state.is_bootstrapped(),
            "refusal must precede native installation"
        );
        assert_eq!(session.state.session_table(), &before_table);
        assert_eq!(
            session.state.public_visibility_snapshot_in(scope).unwrap(),
            before
        );
        assert_eq!(
            session
                .state
                .compile_view_in(scope)
                .unwrap()
                .admission_digest(),
            before_view
        );
        assert!(Arc::ptr_eq(&prefix.snapshot(), &before_prefix));
        assert_eq!(prefix.snapshot().compiler_prefix().next_item(), 0);

        // Refused routes cannot consume the item reservation. Its authenticated
        // bind route still executes and alone advances the sealed prefix.
        assert!(matches!(
            crate::session::world_cell_test_support::source_action_with_original(
                &mut session,
                original_source,
                |session, settlement| session.run_bind_with_sites(
                    "checked bind",
                    code,
                    page,
                    generation,
                    settlement
                )
            ),
            Ok(ResidentOutcome::Completed { .. })
        ));
        assert_eq!(prefix.snapshot().compiler_prefix().next_item(), 1);
    }

    fn authored_lib(root: &Path) -> SessionLib {
        tidepool_testing::eval_harness::require_extract();
        let mut lib = SessionLib::open(SessionId(991), root, ModuleEnv::standalone_default())
            .unwrap()
            .with_validation_include(vec![tidepool_testing::eval_harness::prelude_path()]);
        let recovery = crate::session::recovery_test_fixture::RecoveryFixture::create(root);
        tidepool_testing::with_settlement(|settlement| recovery.attach_root(&mut lib, settlement))
            .unwrap();
        lib
    }

    fn resident_with_replaced_binding(lib: SessionLib) -> TestSession {
        let mut session =
            ResidentSession::unbootstrapped(frunk::HNil, EmptyOutput, 1024, Some(lib));
        let binding = crate::session::prepared::tests::rooted_publication_fixture(
            &mut session.state,
            "answer",
            71,
        );
        session.state.bind(binding).unwrap();
        session.state.mark_stub_generation(Generation(71));
        session
    }

    #[test]
    fn ordinary_owned_startup_and_sync_execution_keep_the_admitted_scope() {
        use crate::session::{
            assemble_expression_module, run_turn, ExpressionLift, TemplateSelector, TurnRequest,
            TurnResult, TurnTemplate,
        };
        use tidepool_testing::effect_surface::TestEffectSurface;

        tidepool_testing::eval_harness::require_extract();
        let effects = TestEffectSurface::minimal(&[tidepool_mcp::agent_tools_decl()]).unwrap();
        let preamble = crate::session::insert_preamble_imports(
            effects.preamble(),
            "Tidepool.Actors.Internal.Agent (installRequestReceiver)",
        );
        let templates = vec![TurnTemplate {
            kind: TemplateSelector::Expr,
            source: assemble_expression_module(
                &preamble,
                "__result",
                effects.row(),
                "{{TURN}}",
                ExpressionLift::Effectful,
            ),
        }];
        for startup in [true, false] {
            let root = tempfile::tempdir().unwrap();
            let mut includes = effects.include_paths().to_vec();
            includes.push(tidepool_testing::eval_harness::actor_sources_path());
            includes.push(root.path().to_path_buf());
            let includes = includes.iter().map(PathBuf::as_path).collect::<Vec<_>>();
            let TurnResult::Expr { compiled, .. } =
                tidepool_testing::with_settlement(|settlement| {
                    run_turn(
                        TurnRequest {
                            exact_context: None,
                            session_id: None,
                            turn_text: "installRequestReceiver >> pure (42 :: Int)",
                            templates: &templates,
                            include: &includes,
                            session_root: root.path(),
                            inject_modules: &[],
                            gen: 1,
                            verdict: None,
                            retained_imports: &[],
                        },
                        settlement,
                    )
                })
                .unwrap()
            else {
                panic!("expected the real compiler's expression target");
            };
            let lib = SessionLib::open(
                SessionId(if startup { 993 } else { 994 }),
                root.path(),
                ModuleEnv::standalone_default(),
            )
            .unwrap();
            let mut session =
                TestSession::unbootstrapped(frunk::HNil, EmptyOutput, 1024 * 1024, Some(lib));
            assert!(session
                .state
                .public_visibility_snapshot_in(ScopeId::ROOT)
                .is_some());
            let source = session.mint_notebook_scope_with_lease(None).unwrap();
            let scope = source.scope();
            session
                .set_actor_execution(
                    SessionRunContext {
                        lexical_scope: scope,
                        ..SessionRunContext::ROOT
                    },
                    EffectRunPolicy::SuspendAll,
                    LivePayloadPolicy::HASKELL_EFFECT_VALUE,
                )
                .unwrap();
            // No CompiledTurn or borrowed code survives this transfer. The
            // admission and installed custody must retain its original inputs.
            let outcome = if startup {
                let prepared = crate::session::PreparedSourceEntry::prepare(
                    Arc::new(compiled),
                    Arc::new(ImageRegistry::new()),
                )
                .unwrap();
                let registry = Arc::new(ImageRegistry::new());
                session.set_image_registry(registry.clone());
                source_action(&mut session, &source, |session, settlement| {
                    let entry = session.prepare_startup_entry(&prepared).unwrap();
                    assert_eq!(
                        registry.hits() + registry.misses(),
                        0,
                        "install uses the exact prepared plan"
                    );
                    drop(prepared);
                    session.run_startup_entry(entry, settlement)
                })
            } else {
                let code = compiled.into_code();
                source_action(&mut session, &source, |session, settlement| {
                    session.run_with_sites("owned ordinary admission", code, settlement)
                })
            }
            .unwrap();
            let ResidentOutcome::Suspended { hole, request, .. } = outcome else {
                panic!("the ordinary target must reach its real AgentTools request");
            };
            let HaskellValue::Con(constructor, fields) = &request else {
                panic!("the actual request has a constructor");
            };
            let declaration = session.parked_request_declaration(&hole).unwrap().clone();
            assert_eq!(declaration.constructor_id(), *constructor);
            assert_eq!(declaration.observed_fields(), fields.len());
            assert_eq!(
                declaration.constructor_identity(),
                &session.data_con_table().get(*constructor).unwrap().identity
            );
            let retired_hole = hole.clone();
            let declaration_weak = Arc::downgrade(&declaration);
            let original = session.parked_original_source(&hole).unwrap();
            assert!(Arc::ptr_eq(&original, source.original_source()));
            let parked = session
                .parked
                .iter()
                .find(|entry| entry.name == hole.cont_id())
                .unwrap()
                .id;
            let site = session
                .state
                .require_prepared()
                .unwrap()
                .parked_site(parked)
                .unwrap();
            let callback = session
                .capture_request_receiver_entry(&hole, i64::try_from(site).unwrap(), RealmId::ROOT)
                .unwrap();
            assert!(
                Arc::ptr_eq(
                    &callback
                        .custody
                        .provenance
                        .original_sources
                        .require_unique(site)
                        .unwrap(),
                    source.original_source(),
                ),
                "the captured real receiver keeps the installing source"
            );
            drop(callback);
            let completed = source_action(&mut session, &source, |session, settlement| {
                session.resume_classified(hole, (), settlement).unwrap()
            });
            let ResidentOutcome::Completed { result, .. } = completed else {
                panic!("the admitted real effect must resume to completion");
            };
            assert_eq!(result.to_json(), serde_json::json!(42));
            assert!(session.parked_request_declaration(&retired_hole).is_none());
            assert_eq!(declaration.constructor_id(), *constructor);
            drop(declaration);
            assert!(
                declaration_weak.upgrade().is_none(),
                "completed frame leaves no declaration-proof registry root"
            );
            assert_eq!(session.run_context.lexical_scope, scope);
            assert!(session.public_visibility_snapshot_in(scope).is_some());
        }
    }

    #[test]
    fn closed_source_startup_owns_fresh_domain_and_survives_prior_source_cutoff() {
        use crate::session::{
            assemble_expression_module, run_turn, ExpressionLift, TemplateSelector, TurnRequest,
            TurnResult, TurnTemplate,
        };
        use tidepool_codegen::prepared_program::CompiledProgram;
        use tidepool_testing::effect_surface::TestEffectSurface;
        tidepool_testing::eval_harness::require_extract();
        let effects = TestEffectSurface::minimal(&[tidepool_mcp::agent_tools_decl()]).unwrap();
        let preamble = crate::session::insert_preamble_imports(
            effects.preamble(),
            "Tidepool.Actors.Internal.Agent (installRequestReceiver)",
        );
        let templates = vec![TurnTemplate {
            kind: TemplateSelector::Expr,
            source: assemble_expression_module(
                &preamble,
                "__result",
                effects.row(),
                "{{TURN}}",
                ExpressionLift::Effectful,
            ),
        }];
        let root = tempfile::tempdir().unwrap();
        let mut includes = effects.include_paths().to_vec();
        includes.push(tidepool_testing::eval_harness::actor_sources_path());
        includes.push(root.path().to_path_buf());
        let includes = includes.iter().map(PathBuf::as_path).collect::<Vec<_>>();
        let TurnResult::Expr { compiled, .. } = tidepool_testing::with_settlement(|settlement| {
            run_turn(
                TurnRequest {
                    exact_context: None,
                    session_id: None,
                    turn_text: "installRequestReceiver >> pure (42 :: Int)",
                    templates: &templates,
                    include: &includes,
                    session_root: root.path(),
                    inject_modules: &[],
                    gen: 1,
                    verdict: None,
                    retained_imports: &[],
                },
                settlement,
            )
        })
        .unwrap() else {
            panic!("actual source expression target");
        };
        let prepared = crate::session::PreparedSourceEntry::prepare(
            Arc::new(compiled),
            Arc::new(ImageRegistry::new()),
        )
        .unwrap();
        let prepared_images = CompiledProgram::successful_image_compilations();
        let lib =
            SessionLib::open(SessionId(995), root.path(), ModuleEnv::standalone_default()).unwrap();
        let mut session =
            TestSession::unbootstrapped(frunk::HNil, EmptyOutput, 1024 * 1024, Some(lib));
        let prior = session.mint_unpublished_notebook_scope(None).unwrap();
        // Keep A's actual physical installation alive while the same immutable
        // compiled entry is freshly instantiated for B in this machine.
        let prior_entry = session
            .with_source_compiler_transaction(
                prior.lease().original_source().clone(),
                tidepool_toolchain::artifacts::CompileWorkload::Foreground,
                crate::CompilerTransactionCancellation::new(),
                None,
                |_| {},
                |session, _| session.prepare_source_startup_entry(&prepared),
            )
            .unwrap()
            .into_outcome()
            .action
            .unwrap();
        {
            let facts = prior_entry
                .entry
                .provenance
                .original_sources
                .collect_facts(None);
            assert!(!facts.is_empty());
            for (site, origin) in &facts {
                assert!(Arc::ptr_eq(
                    &origin.require_unique(*site).unwrap(),
                    prior.lease().original_source()
                ));
            }
        }
        let candidate = session.mint_unpublished_notebook_scope(None).unwrap();
        let source = candidate.lease().original_source().clone();
        session
            .set_actor_execution(
                SessionRunContext {
                    lexical_scope: candidate.lease().scope(),
                    ..SessionRunContext::ROOT
                },
                EffectRunPolicy::HandleOrSuspend,
                LivePayloadPolicy::HASKELL_EFFECT_VALUE,
            )
            .unwrap();
        let prepare = |session: &mut TestSession| {
            session
                .with_source_compiler_transaction(
                    source.clone(),
                    tidepool_toolchain::artifacts::CompileWorkload::Foreground,
                    crate::CompilerTransactionCancellation::new(),
                    None,
                    |_| {},
                    |session, _| session.prepare_source_startup_entry(&prepared),
                )
                .unwrap()
                .into_outcome()
                .action
                .unwrap()
        };
        let before = session.run_context;
        let abandoned = prepare(&mut session);
        assert_eq!(
            session.run_context, before,
            "runtime preparation never changes ambient placement"
        );
        assert_ne!(
            abandoned.installation_scope.scope(),
            candidate.lease().scope()
        );
        let program = abandoned.entry.program.unwrap();
        let cancelled = session.mint_unpublished_notebook_scope(None).unwrap();
        let cancelled_source = cancelled.lease().original_source().clone();
        let cancelled_entry = session
            .with_source_compiler_transaction(
                cancelled_source.clone(),
                tidepool_toolchain::artifacts::CompileWorkload::Foreground,
                crate::CompilerTransactionCancellation::new(),
                None,
                |_| {},
                |session, _| session.prepare_source_startup_entry(&prepared),
            )
            .unwrap()
            .into_outcome()
            .action
            .unwrap();
        let cancelled_program = cancelled_entry.entry.program.unwrap();
        drop(cancelled);
        assert!(matches!(
            cancelled_source.source_admission().admit(),
            Err(super::super::SourceAdmissionError::Closed {
                phase: super::super::SourceAdmissionPhase::ScopeRetired,
                ..
            })
        ));
        drop(cancelled_entry);
        drop(abandoned);
        assert!(session.settle_dropped_custody() >= 2);
        assert!(
            !session.state.require_prepared().unwrap().unpin(program),
            "pre-hole cancellation released actual install pin"
        );
        assert!(
            !session
                .state
                .require_prepared()
                .unwrap()
                .unpin(cancelled_program),
            "provisional cancellation released its exact private install pin"
        );
        let entry = prepare(&mut session);
        let wrong_scope = session
            .with_source_compiler_transaction(
                source.clone(),
                tidepool_toolchain::artifacts::CompileWorkload::Foreground,
                crate::CompilerTransactionCancellation::new(),
                None,
                |_| {},
                |session, settlement| session.run_source_startup_entry(entry, settlement),
            )
            .unwrap()
            .into_outcome()
            .action;
        assert!(matches!(wrong_scope, Err(ResidentError::StaleStartupEntry)));
        session.settle_dropped_custody();
        let entry = prepare(&mut session);
        session
            .set_run_context(SessionRunContext {
                lexical_scope: entry.installation_scope.scope(),
                ..SessionRunContext::ROOT
            })
            .unwrap();
        let wrong_source = session
            .with_source_compiler_transaction(
                prior.lease().original_source().clone(),
                tidepool_toolchain::artifacts::CompileWorkload::Foreground,
                crate::CompilerTransactionCancellation::new(),
                None,
                |_| {},
                |session, settlement| session.run_source_startup_entry(entry, settlement),
            )
            .unwrap()
            .into_outcome()
            .action;
        assert!(matches!(
            wrong_source,
            Err(ResidentError::Session(SessionError::SourceAdmission(
                super::super::SourceAdmissionError::DifferentOriginalSource
            )))
        ));
        session.settle_dropped_custody();
        let entry = prepare(&mut session);
        assert_eq!(
            CompiledProgram::successful_image_compilations(),
            prepared_images,
            "fresh installations consume the entry's held native images"
        );
        let sites = {
            let facts = entry.entry.provenance.original_sources.collect_facts(None);
            assert!(
                !facts.is_empty(),
                "actual effect site must exercise closed-source origin issuance"
            );
            for (site, origin) in &facts {
                assert!(Arc::ptr_eq(&origin.require_unique(*site).unwrap(), &source));
            }
            facts.len()
        };
        let captured_a = session
            .retain_lexical_scope(prior_entry.installation_scope.scope())
            .unwrap();
        assert!(
            !session
                .state
                .bindings()
                .native_domain_selection_in(session.state.scope_tree(), captured_a.scope(),)
                .unwrap()
                .roots()
                .is_empty(),
            "the capture retains A's actual installed native instances"
        );
        session
            .set_run_context(SessionRunContext {
                lexical_scope: captured_a.scope(),
                ..SessionRunContext::ROOT
            })
            .unwrap();
        let cutoff = prior.lease().source_admission().fence_if_idle().unwrap();
        assert!(prior.lease().admit_source().is_err());
        let before_refusal = session.residency();
        let before_images = CompiledProgram::successful_image_compilations();
        let refused = session
            .with_source_compiler_transaction(
                source.clone(),
                tidepool_toolchain::artifacts::CompileWorkload::Foreground,
                crate::CompilerTransactionCancellation::new(),
                None,
                |_| {},
                |session, _| session.prepare_startup_entry(&prepared),
            )
            .unwrap()
            .into_outcome();
        assert!(
            matches!(refused.action,
            Err(ResidentError::Session(SessionError::SourceAdmission(
                super::super::SourceAdmissionError::Closed { scope, .. }
            ))) if scope == prior.lease().scope()),
            "an actual captured A environment cannot admit new work after A is fenced"
        );
        assert!(matches!(
            refused.close,
            crate::CompilerTransactionClose::NotStarted
        ));
        assert_eq!(session.residency(), before_refusal);
        assert_eq!(
            CompiledProgram::successful_image_compilations(),
            before_images
        );

        assert!(
            candidate.lease().admit_source().is_ok(),
            "B has no prior-A source edge"
        );
        session
            .set_run_context(SessionRunContext {
                lexical_scope: entry.installation_scope.scope(),
                ..SessionRunContext::ROOT
            })
            .unwrap();
        let completed = session
            .with_source_compiler_transaction(
                source.clone(),
                tidepool_toolchain::artifacts::CompileWorkload::Foreground,
                crate::CompilerTransactionCancellation::new(),
                None,
                |_| {},
                |session, settlement| session.run_source_startup_entry(entry, settlement),
            )
            .unwrap()
            .into_outcome()
            .action
            .unwrap();
        let ResidentOutcome::Suspended { hole, .. } = completed else {
            panic!("closed B reaches its actual effect site after A cutoff");
        };
        let completed = session
            .with_source_compiler_transaction(
                source,
                tidepool_toolchain::artifacts::CompileWorkload::Foreground,
                crate::CompilerTransactionCancellation::new(),
                None,
                |_| {},
                |session, settlement| session.resume_classified(hole, (), settlement).unwrap(),
            )
            .unwrap()
            .into_outcome()
            .action;
        let ResidentOutcome::Completed { result, .. } = completed else {
            panic!("the actual accepted effect continuation completes once");
        };
        assert_eq!(result.to_json(), serde_json::json!(42));
        eprintln!(
            "actual closed source executed after prior cutoff; witnessed native sites={sites}"
        );
        cutoff.reopen(prior.lease().original_source()).unwrap();
        let prior_program = prior_entry.entry.program.unwrap();
        drop(prior_entry);
        session.settle_dropped_custody();
        assert!(!session
            .state
            .require_prepared()
            .unwrap()
            .unpin(prior_program));
    }

    #[test]
    fn staged_authored_refusal_preserves_binding_visibility_before_retry() {
        let root = tempfile::tempdir().unwrap();
        let lib = authored_lib(root.path());
        let mut session = resident_with_replaced_binding(lib);
        let receipt = tidepool_testing::with_settlement(|settlement| {
            session
                .state
                .lib()
                .declaration_receipt(&["answer :: Int\nanswer = 42"], settlement)
        })
        .unwrap()
        .unwrap();
        let staged = tidepool_testing::with_settlement(|settlement| {
            session.stage_declarations_in(
                ScopeId::ROOT,
                &receipt,
                &SourceImports::new(),
                &[],
                settlement,
            )
        })
        .unwrap();
        let before = session
            .public_visibility_snapshot_in(ScopeId::ROOT)
            .unwrap();
        let durable_before =
            crate::session::recovery_test_fixture::domain_state(session.state.lib());
        let store = session
            .state
            .lib()
            .durable_graph
            .as_ref()
            .unwrap()
            .store
            .clone();
        store.inject_fault(crate::session::recovery_store::StoreFault::BeforeCommit);
        assert!(session.adopt_staged_declaration_in(staged.clone()).is_err());
        assert_eq!(
            session.public_visibility_snapshot_in(ScopeId::ROOT),
            Some(before)
        );
        assert!(session.state.resolve_in(ScopeId::ROOT, "answer").is_some());
        assert_eq!(
            crate::session::recovery_test_fixture::domain_state(session.state.lib()),
            durable_before
        );
        assert!(store.ensure_ready().is_ok());
        let commit = session.adopt_staged_declaration_in(staged.clone()).unwrap();
        assert_eq!(commit.generation, Generation(1));
        assert_eq!(commit.evicted_values, ["answer"]);
        assert!(session.state.resolve_in(ScopeId::ROOT, "answer").is_none());
        let published = session
            .public_visibility_snapshot_in(ScopeId::ROOT)
            .unwrap();
        assert_eq!(published.epoch, 1);
        assert_eq!(published.declaration_tip, Generation(1));
        assert!(published.bindings.is_empty());
        assert!(matches!(
            session.adopt_staged_declaration_in(staged.clone()),
            Err(SessionError::StaleStagedDeclaration)
        ));
        session.discard_staged_declaration(&staged);
        assert!(root
            .path()
            .join(staged.module().relative_hs_path())
            .exists());
    }

    #[test]
    fn direct_authored_reservation_refusal_preserves_visibility_before_retry() {
        let root = tempfile::tempdir().unwrap();
        let lib = authored_lib(root.path());
        let mut session = resident_with_replaced_binding(lib);
        let before = session
            .public_visibility_snapshot_in(ScopeId::ROOT)
            .unwrap();
        let original = session
            .state
            .resolve_in(ScopeId::ROOT, "answer")
            .unwrap()
            .id;
        let durable_before =
            crate::session::recovery_test_fixture::domain_state(session.state.lib());
        let store = session
            .state
            .lib()
            .durable_graph
            .as_ref()
            .unwrap()
            .store
            .clone();
        store.inject_fault(crate::session::recovery_store::StoreFault::BeforeCommit);
        let refused = tidepool_testing::with_settlement(|settlement| {
            session.define_scoped_with_imports_in(
                ScopeId::ROOT,
                &["answer :: Int\nanswer = 42"],
                &SourceImports::new(),
                settlement,
            )
        })
        .unwrap_err();
        assert!(matches!(refused, SessionError::RecoveryStoreRefused(_)));
        assert_eq!(
            session.public_visibility_snapshot_in(ScopeId::ROOT),
            Some(before)
        );
        assert_eq!(
            session
                .state
                .resolve_in(ScopeId::ROOT, "answer")
                .unwrap()
                .id,
            original
        );
        assert_eq!(session.state.lib().generation(), Generation(0));
        assert_eq!(
            crate::session::recovery_test_fixture::domain_state(session.state.lib()),
            durable_before
        );
        assert!(store.ensure_ready().is_ok());
        let committed = tidepool_testing::with_settlement(|settlement| {
            session.define_scoped_with_imports_in(
                ScopeId::ROOT,
                &["answer :: Int\nanswer = 42"],
                &SourceImports::new(),
                settlement,
            )
        })
        .unwrap();
        assert_eq!(committed, Generation(1));
        assert!(session.state.resolve_in(ScopeId::ROOT, "answer").is_none());
        let published = session
            .public_visibility_snapshot_in(ScopeId::ROOT)
            .unwrap();
        assert_eq!(published.epoch, 1);
        assert_eq!(published.declaration_tip, Generation(1));
        assert!(published.bindings.is_empty());
        assert!(session
            .state
            .lib()
            .log
            .certified_authored_at(Generation(1))
            .is_some());
    }

    #[test]
    fn authored_native_readiness_shares_run_fence_and_rejects_transferred_epoch() {
        use crate::session::world_cell_test_support::{
            bootstrap_state_world_for, bootstrap_world_for, state_source_action, InputRecipe,
        };
        use crate::session::{RecoveryPublicOwner, RuntimeLexicalScopeLease, SessionError};

        tidepool_testing::eval_harness::require_extract();
        let effects = tidepool_testing::effect_surface::TestEffectSurface::minimal(&[]).unwrap();
        let recipe = InputRecipe::capture(
            effects.preamble().to_owned(),
            effects.row().to_owned(),
            effects.include_paths().to_vec(),
        );
        let admit = |session: &mut PersistentSession,
                     owner: &RecoveryPublicOwner,
                     source: &Arc<RuntimeLexicalScopeLease>| {
            state_source_action(session, source.original_source().clone(), |session| {
                session.begin_durable_private_execution(owner, source.scope())
            })
        };
        let root = tempfile::tempdir().unwrap();
        let recovery = crate::session::recovery_test_fixture::RecoveryFixture::create(root.path());
        let mut lib =
            SessionLib::open(SessionId(997), root.path(), ModuleEnv::standalone_default())
                .unwrap()
                .with_validation_include(recipe.include.clone());
        tidepool_testing::with_settlement(|settlement| recovery.attach_root(&mut lib, settlement))
            .unwrap();
        let mut session =
            ResidentSession::unbootstrapped(frunk::HNil, EmptyOutput, 1024, Some(lib));
        let source = session.mint_notebook_scope_with_lease(None).unwrap();
        let public = source.scope();
        let owner = crate::session::RecoveryPublicOwner::new(
            &tidepool_repr::ActorPath::parse("root/authored").unwrap(),
            1,
        )
        .unwrap();
        session
            .initialize_durable_public_scope(owner.clone(), public)
            .unwrap();
        let readiness = session.durable_public_readiness(&owner, public).unwrap();
        let sibling_source = session.mint_notebook_scope_with_lease(None).unwrap();
        let sibling_scope = sibling_source.scope();
        let sibling_owner = crate::session::RecoveryPublicOwner::new(
            &tidepool_repr::ActorPath::parse("root/sibling").unwrap(),
            1,
        )
        .unwrap();
        session
            .initialize_durable_public_scope(sibling_owner.clone(), sibling_scope)
            .unwrap();
        let sibling = session
            .durable_public_readiness(&sibling_owner, sibling_scope)
            .unwrap();
        let public_before = session.public_visibility_snapshot_in(public).unwrap();
        let sibling_before = session
            .public_visibility_snapshot_in(sibling_scope)
            .unwrap();
        bootstrap_world_for(&mut session, &recipe, &source);
        bootstrap_world_for(&mut session, &recipe, &sibling_source);
        let _execution = admit(&mut session.state, &owner, &source).unwrap();
        let _sibling_execution =
            admit(&mut session.state, &sibling_owner, &sibling_source).unwrap();
        assert!(readiness.is_ready());
        assert!(sibling.is_ready());

        recovery
            .store
            .inject_fault(crate::session::recovery_store::StoreFault::CommitError);
        assert!(session
            .state
            .lib_mut()
            .reserve_declaration_generation_durable()
            .is_err());
        assert!(!readiness.is_ready());
        assert!(!sibling.is_ready());
        for (actor, lease) in [(&owner, &source), (&sibling_owner, &sibling_source)] {
            assert!(matches!(
                admit(&mut session.state, actor, lease),
                Err(SessionError::RecoveryStore(_))
            ));
        }
        assert_eq!(
            session.public_visibility_snapshot_in(public),
            Some(public_before)
        );
        assert_eq!(
            session.public_visibility_snapshot_in(sibling_scope),
            Some(sibling_before)
        );
        let reopened =
            crate::session::recovery_test_fixture::RecoveryFixture::reopen(recovery.owner.clone());
        assert!(reopened.state().allocation_ceiling >= Generation(1));
        let mut lib =
            SessionLib::open(SessionId(998), root.path(), ModuleEnv::standalone_default()).unwrap();
        tidepool_testing::with_settlement(|settlement| reopened.attach_root(&mut lib, settlement))
            .unwrap();
        let mut recovered = PersistentSession::new(
            Some(lib.with_validation_include(recipe.include.clone())),
            1024,
        );
        let recovered_public = recovered.recover_public_scope(&owner).unwrap();
        let recovered_sibling = recovered.recover_public_scope(&sibling_owner).unwrap();
        let restored = recovered
            .adopt_initial_notebook_scope(recovered_public)
            .unwrap();
        let restored_sibling = recovered
            .adopt_initial_notebook_scope(recovered_sibling)
            .unwrap();
        for (actor, lease) in [(&owner, &restored), (&sibling_owner, &restored_sibling)] {
            bootstrap_state_world_for(&mut recovered, &recipe, lease);
            admit(&mut recovered, actor, lease).unwrap();
        }
        assert!(!readiness.is_ready());
        assert!(!sibling.is_ready());
        let current = recovered
            .durable_public_readiness(&owner, recovered_public)
            .unwrap();
        let next = recovered
            .prepare_execution_admission_epoch_advance()
            .unwrap();
        recovered.invalidate_execution_admissions_after_owner_transfer(next);
        assert!(!current.is_ready());
        assert!(!current.is_current());
        let current = recovered
            .durable_public_readiness(&owner, recovered_public)
            .unwrap();
        assert!(current.is_ready());
        drop(recovered);
        assert!(!current.is_ready());
        assert!(!current.is_current());
    }
}

#[cfg(test)]
#[allow(
    clippy::items_after_test_module,
    reason = "this test module sits next to the host-binding-authority code it covers; the \
              eval-thread types below it belong at module end"
)]
mod host_binding_authority_tests {
    use super::*;
    use tidepool_repr::execution_schema::testing;

    #[test]
    fn same_name_from_an_untrusted_unit_cannot_mount_as_json() {
        let binder = BoundBinder {
            name: "input".into(),
            var_id: 1,
            module: "Tidepool.Session.Val.G1".into(),
            tier: ValueTier::ForceData,
            type_display: "Tidepool.Aeson.Value.Value".into(),
            root_head: Some(testing::type_identity(SymbolIdentity {
                unit: "shadowed-value-0.1".into(),
                module: "Tidepool.Aeson.Value".into(),
                namespace: "type".into(),
                occurrence: "Value".into(),
                record_parent: None,
            })),
            // The extractor refuses to mint JsonValue for the wrong unit.
            host_authority: None,
        };
        assert!(require_host_binding_authority(&binder, HostBindingType::JSON_VALUE).is_err());
    }
}

/// The result crossing the eval-thread boundary carries typed [`ValueHandle`]
/// identities. The owning machine retains their values under the turn's
/// resource scope until publication adopts them into ROOT.
enum ParkedRun {
    CompletedValue(Option<HaskellValue>),
    Suspended {
        id: ContinuationId,
        request: HaskellValue,
        context: Arc<super::prepared::PreparedRequestDeclaration>,
    },
    Deferred {
        id: ContinuationId,
        request: HaskellValue,
        context: Arc<super::prepared::PreparedRequestDeclaration>,
        work: DeferredEffect,
    },
}

/// The three ways a resident eval thread's lifecycle can resolve — spawn
/// failure, a caught panic, or a completed run of `body` (itself carrying its
/// own `Result`). Distinct from `SpawnError`/join-panic being conflated into
/// one `.expect()`, which is exactly what let a spawn failure escape as an
/// unguarded panic.
enum EvalThreadOutcome<T> {
    Ran(Result<T, EffectError>),
    Panicked(Box<dyn std::any::Any + Send>),
    SpawnFailed(std::io::Error),
}

/// Map a caught panic payload (a Rust-level fault that unwound past the JIT's
/// own `with_signal_protection` — a genuine bug, not a language-level error) to
/// a run error carrying the payload string.
fn panic_to_run_error(payload: Box<dyn std::any::Any + Send>) -> ResidentError {
    let detail = crate::panic_payload_message(payload);
    ResidentError::Run(RuntimeError::Jit(EffectError::Handler(format!(
        "resident turn panicked: {detail}"
    ))))
}

#[cfg(test)]
#[path = "world_cell_test_support.rs"]
pub(in crate::session) mod world_cell_test_support;

#[cfg(test)]
#[path = "exact_recovery_acceptance_tests.rs"]
pub(in crate::session) mod exact_recovery_acceptance_tests;

#[cfg(test)]
#[path = "resident_paired_publication_tests.rs"]
mod paired_publication_tests;

#[cfg(test)]
#[path = "turn_finalization_tests.rs"]
mod turn_finalization_tests;

#[cfg(test)]
#[path = "activation_input_tests.rs"]
mod activation_input_tests;

#[cfg(test)]
pub(in crate::session) use activation_input_tests::run_historical_original_recovery_fixture;

#[cfg(test)]
pub(in crate::session) use activation_input_tests::run_checked_native_source_selection;

#[cfg(test)]
mod source_origin_tests {
    #[derive(Clone)]
    struct EmptyOutput;
    impl OutputSink for EmptyOutput {
        fn drain(&self) -> Vec<String> {
            Vec::new()
        }
        fn snapshot(&self) -> Vec<String> {
            Vec::new()
        }
    }

    use super::*;
    use proptest::prelude::*;
    use std::collections::BTreeSet;

    fn site(id: u64) -> YieldSite {
        YieldSite {
            site: id,
            origin: "SameCompilerEvidence".into(),
            ordinal: 0,
            ty: "Int".into(),
            modules: vec![],
            heads: vec![],
            inputs: vec![],
            input_type_witnesses: vec![],
            reply_declaration: None,
            request_type_signatures: None,
        }
    }

    fn issued(
        site_id: u64,
        source: &Arc<super::super::RuntimeOriginalSource>,
    ) -> ProgramProvenance {
        let mut provenance = ProgramProvenance::from_sites(&[site(site_id)]).unwrap();
        provenance
            .original_sources
            .replace_origin(site_id, RuntimeSourceOrigin::Known(source.clone()));
        provenance
    }

    #[test]
    fn independent_source_owners_survive_identical_compiler_evidence() {
        let mut a = PersistentSession::new(None, 1024);
        let mut b = PersistentSession::new(None, 1024);
        let lexical_a = a.mint_notebook_scope_with_lease(None).unwrap();
        let lexical_b = b.mint_notebook_scope_with_lease(None).unwrap();
        let source_a = lexical_a.original_source().clone();
        let source_b = lexical_b.original_source().clone();
        source_a.validate_source_issuer().unwrap();
        source_b.validate_source_issuer().unwrap();
        assert_ne!(source_a.scope(), ScopeId::ROOT);
        assert_ne!(source_b.scope(), ScopeId::ROOT);
        assert!(!Arc::ptr_eq(&source_a, &source_b));
        let mut provenance = issued(17, &source_a);
        provenance.merge(&issued(17, &source_a)).unwrap();
        drop(lexical_a);
        drop(lexical_b);
        a.reap_admission_leases();
        b.reap_admission_leases();
        assert!(!a.scope_tree().is_live(source_a.scope()));
        assert!(!b.scope_tree().is_live(source_b.scope()));
        source_a.validate_source_issuer().unwrap();
        source_b.validate_source_issuer().unwrap();
        assert!(Arc::ptr_eq(
            &provenance
                .original_sources
                .source(17)
                .require_unique(17)
                .unwrap(),
            &source_a
        ));
        provenance.merge(&issued(17, &source_b)).unwrap();
        assert!(matches!(
            provenance.original_sources.source(17).require_unique(17),
            Err(ResidentError::AmbiguousOriginalSource {
                site: 17,
                origins: 2
            })
        ));
    }

    #[test]
    fn unknown_same_site_stays_missing_in_both_merge_orders() {
        let mut owner = PersistentSession::new(None, 1024);
        let lexical = owner.mint_notebook_scope_with_lease(None).unwrap();
        let source = lexical.original_source().clone();
        source.validate_source_issuer().unwrap();
        assert_ne!(source.scope(), ScopeId::ROOT);
        let known = issued(17, &source);
        let shared = known.original_sources.clone();
        let (shared_stats, rows) =
            NativeSourceCustody::structural_stats_many([&shared, &known.original_sources]);
        assert_eq!((shared_stats.nodes, shared_stats.leaves, rows), (1, 1, 1));
        let mut selected = shared.select([17, 19]);
        selected.merge(&NativeSourceCustody::unknown([17]));
        assert!(matches!(
            selected.require_unique(17),
            Err(ResidentError::MissingOriginalSource {
                known_origins: 1,
                ..
            })
        ));
        assert!(matches!(
            selected.require_unique(19),
            Err(ResidentError::MissingOriginalSource {
                known_origins: 0,
                ..
            })
        ));
        assert!(Arc::ptr_eq(&shared.require_unique(17).unwrap(), &source));
        let unknown = ProgramProvenance::from_sites(&[site(17)]).unwrap();
        for (mut left, right) in [(known.clone(), unknown.clone()), (unknown, known)] {
            left.merge(&right).unwrap();
            assert!(matches!(
                left.original_sources.source(17).require_unique(17),
                Err(ResidentError::MissingOriginalSource {
                    site: 17,
                    known_origins: 1
                })
            ));
            assert!(Arc::ptr_eq(
                &left.original_sources.source(17).known()[0],
                &source
            ));
        }
    }

    #[test]
    fn fresh_target_and_retained_dependency_keep_distinct_site_owners() {
        let mut owner = PersistentSession::new(None, 1024);
        let lexical_a = owner.mint_notebook_scope_with_lease(None).unwrap();
        let lexical_b = owner.mint_notebook_scope_with_lease(None).unwrap();
        let source_a = lexical_a.original_source().clone();
        let source_b = lexical_b.original_source().clone();
        source_a.validate_source_issuer().unwrap();
        source_b.validate_source_issuer().unwrap();
        assert_ne!(source_a.scope(), ScopeId::ROOT);
        assert_ne!(source_b.scope(), ScopeId::ROOT);
        assert!(!Arc::ptr_eq(&source_a, &source_b));
        let mut provenance = issued(23, &source_b);
        provenance.merge(&issued(17, &source_a)).unwrap();
        assert!(Arc::ptr_eq(
            &provenance
                .original_sources
                .source(17)
                .require_unique(17)
                .unwrap(),
            &source_a
        ));
        assert!(Arc::ptr_eq(
            &provenance
                .original_sources
                .source(23)
                .require_unique(23)
                .unwrap(),
            &source_b
        ));
    }

    #[test]
    fn metadata_merge_keeps_runtime_sources_pending() {
        let mut owner = PersistentSession::new(None, 1024);
        let lexical = owner.mint_notebook_scope_with_lease(None).unwrap();
        let source = lexical.original_source().clone();
        source.validate_source_issuer().unwrap();
        let known = issued(17, &source);
        let mut metadata = ProgramProvenance::default();
        for _ in 0..3 {
            metadata.merge_metadata(&known).unwrap();
        }
        assert_eq!(metadata.sites.keys().copied().collect::<Vec<_>>(), [17]);
        assert!(
            metadata.original_sources.is_empty(),
            "compiler metadata preflight does not select runtime sources"
        );
    }

    #[test]
    fn bulk_selection_releases_unselected_actual_source_owners() {
        let mut owner = PersistentSession::new(None, 1024);
        let a = owner.mint_notebook_scope_with_lease(None).unwrap();
        let b = owner.mint_notebook_scope_with_lease(None).unwrap();
        let source_a = a.original_source().clone();
        let source_b = b.original_source().clone();
        source_a.validate_source_issuer().unwrap();
        source_b.validate_source_issuer().unwrap();
        let weak_a = Arc::downgrade(&source_a);
        let weak_b = Arc::downgrade(&source_b);
        let a_facts = NativeSourceCustody::from_facts(BTreeMap::from([(
            17,
            RuntimeSourceOrigin::Known(source_a.clone()),
        )]));
        let b_facts = NativeSourceCustody::from_facts(BTreeMap::from([(
            23,
            RuntimeSourceOrigin::Known(source_b.clone()),
        )]));
        let shared = NativeSourceCustody::union_many([&a_facts, &b_facts, &a_facts]);
        let selected = shared.select([17, 19]);
        assert!(Arc::ptr_eq(
            &selected.require_unique(17).unwrap(),
            &source_a
        ));
        assert!(matches!(
            selected.require_unique(19),
            Err(ResidentError::MissingOriginalSource {
                known_origins: 0,
                ..
            })
        ));
        let (stats, rows) = NativeSourceCustody::structural_stats_many([&selected]);
        assert_eq!((stats.nodes, stats.edges, stats.leaves, rows), (1, 0, 1, 2));
        drop((a_facts, b_facts, shared, source_a, source_b, a, b));
        owner.reap_admission_leases();
        assert!(
            weak_b.upgrade().is_none(),
            "selected custody must not retain the unselected issuer"
        );
        let source = selected.require_unique(17).unwrap();
        source.validate_source_issuer().unwrap();
        source.with_open_source_admission(|| ()).unwrap();
        drop(source);
        assert!(weak_a.upgrade().is_some());
        drop(selected);
        assert!(
            weak_a.upgrade().is_none(),
            "the final selected root releases the actual issuer"
        );
        owner.reap_admission_leases();
    }

    #[test]
    fn deep_source_custody_chain_stores_only_direct_facts_and_drops_iteratively() {
        const COUNT: usize = 8192;
        let mut owner = PersistentSession::new(None, 1024);
        let lexical = owner.mint_notebook_scope_with_lease(None).unwrap();
        let source = lexical.original_source().clone();
        source.validate_source_issuer().unwrap();
        let mut roots = Vec::with_capacity(COUNT);
        let mut flat = BTreeMap::new();
        for site in 0..COUNT as u64 {
            let leaf = NativeSourceCustody::from_facts(BTreeMap::from([(
                site,
                RuntimeSourceOrigin::Known(source.clone()),
            )]));
            let root = match roots.last() {
                Some(previous) => NativeSourceCustody::union_many([previous, &leaf]),
                None => leaf,
            };
            roots.push(root);
            flat.insert(site, RuntimeSourceOrigin::Known(source.clone()));
        }
        let (stats, rows) = NativeSourceCustody::structural_stats_many(roots.iter());
        assert_eq!(
            (stats.nodes, stats.edges, stats.leaves, rows),
            (2 * COUNT - 1, 2 * (COUNT - 1), COUNT, COUNT)
        );
        let last = roots.last().unwrap();
        assert!(last.same_selected_acquisitions(&NativeSourceCustody::from_facts(flat)));
        let selected = last.select([0, COUNT as u64 - 1]);
        for (site, origin) in selected.lookup([0, COUNT as u64 - 1]) {
            assert!(Arc::ptr_eq(&origin.require_unique(site).unwrap(), &source));
        }
        let (selected_stats, rows) = NativeSourceCustody::structural_stats_many([&selected]);
        assert_eq!(
            (
                selected_stats.nodes,
                selected_stats.edges,
                selected_stats.leaves,
                rows
            ),
            (1, 0, 1, 2)
        );
        drop(roots);
        drop(selected);
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(128))]
        #[test]
        fn shared_overlapping_graph_shapes_match_independent_flat_source_facts(
            history in prop::collection::vec((0u64..7, 0usize..3, 0u8..3, any::<usize>(), any::<usize>()), 1..65),
        ) {
            let mut owner = PersistentSession::new(None, 1024);
            let lexical = (0..3).map(|_| owner.mint_notebook_scope_with_lease(None).unwrap()).collect::<Vec<_>>();
            let sources = lexical.iter().map(|lease| lease.original_source().clone()).collect::<Vec<_>>();
            for source in &sources { source.validate_source_issuer().unwrap(); }
            let mut roots = vec![NativeSourceCustody::default()];
            let mut models = vec![BTreeMap::<u64, (BTreeSet<usize>, bool)>::new()];
            for (site, source, kind, left, right) in &history {
                let left = *left % roots.len();
                let right = *right % roots.len();
                let mut model = models[left].clone();
                for (site, (known, unknown)) in &models[right] {
                    let entry = model.entry(*site).or_default();
                    entry.0.extend(known.iter().copied());
                    entry.1 |= *unknown;
                }
                let entry = model.entry(*site).or_default();
                if *kind != 2 { entry.0.insert(*source); }
                entry.1 |= *kind != 0;
                let origin = match *kind {
                    0 => RuntimeSourceOrigin::Known(sources[*source].clone()),
                    1 => RuntimeSourceOrigin::Unknown(vec![sources[*source].clone()]),
                    _ => RuntimeSourceOrigin::Unknown(Vec::new()),
                };
                let leaf = NativeSourceCustody::from_facts(BTreeMap::from([(*site, origin)]));
                let actual = NativeSourceCustody::union_many([&roots[left], &roots[right], &leaf, &roots[left]]);
                let flat = model.iter().map(|(site, (owners, unknown))| {
                    let known = owners.iter().map(|owner| sources[*owner].clone()).collect::<Vec<_>>();
                    let origin = if *unknown { RuntimeSourceOrigin::Unknown(known) }
                        else if known.len() == 1 { RuntimeSourceOrigin::Known(known[0].clone()) }
                        else { RuntimeSourceOrigin::Ambiguous(known) };
                    (*site, origin)
                }).collect();
                prop_assert!(actual.same_selected_acquisitions(&NativeSourceCustody::from_facts(flat)));
                let observed = actual.collect_facts(None);
                prop_assert_eq!(observed.keys().collect::<Vec<_>>(), model.keys().collect::<Vec<_>>());
                for (site, (owners, unknown)) in &model {
                    let fact = &observed[site];
                    let actual_owners = fact.known().iter().map(|held| sources.iter().position(|issued| Arc::ptr_eq(held, issued)).unwrap()).collect::<BTreeSet<_>>();
                    prop_assert_eq!(&actual_owners, owners);
                    prop_assert_eq!(matches!(fact, RuntimeSourceOrigin::Unknown(_)), *unknown);
                    prop_assert_eq!(fact.known().len(), owners.len());
                }
                roots.push(actual);
                models.push(model);
            }
            let (stats, rows) = NativeSourceCustody::structural_stats_many(roots.iter());
            prop_assert_eq!(stats.leaves, history.len());
            prop_assert_eq!(rows, history.len());
            prop_assert!(stats.nodes <= 2 * history.len());
            prop_assert!(stats.edges <= 3 * history.len());
        }
    }

    #[test]
    fn missing_per_site_runtime_evidence_is_unknown_at_owner_boundaries() {
        let mut owner = PersistentSession::new(None, 1024);
        let lexical = owner.mint_notebook_scope_with_lease(None).unwrap();
        let source = lexical.original_source().clone();
        source.validate_source_issuer().unwrap();
        let known = issued(17, &source);
        let mut missing = known.clone();
        missing.original_sources = NativeSourceCustody::default();
        for (mut left, right) in [(missing.clone(), known.clone()), (known, missing.clone())] {
            left.merge(&right).unwrap();
            assert!(matches!(
                left.original_sources.source(17).require_unique(17),
                Err(ResidentError::MissingOriginalSource {
                    site: 17,
                    known_origins: 1
                })
            ));
        }
        let mut missing_custody = missing.source_custody();
        assert!(matches!(
            missing_custody.require_unique(17),
            Err(ResidentError::MissingOriginalSource {
                known_origins: 0,
                ..
            })
        ));
        missing_custody.merge(&issued(17, &source).source_custody());
        assert!(matches!(
            missing_custody.require_unique(17),
            Err(ResidentError::MissingOriginalSource {
                known_origins: 1,
                ..
            })
        ));
        assert!(ProgramProvenance::default().source_custody().is_empty());
        let mut metadata_only = ProgramProvenance::default();
        metadata_only.sites.insert(17, site(17));
        metadata_only.extend(&[site(17)]).unwrap();
        assert!(matches!(
            metadata_only.original_sources.source(17).require_unique(17),
            Err(ResidentError::MissingOriginalSource {
                known_origins: 0,
                ..
            })
        ));
        let mut raw = ProgramProvenance::default();
        raw.original_sources = NativeSourceCustody::complete(
            [31],
            BTreeMap::from([(29, RuntimeSourceOrigin::Known(source.clone()))]),
        );
        assert!(raw.sites.is_empty());
        assert!(raw.authenticated_inputs.is_empty());
        assert!(Arc::ptr_eq(
            &raw.original_sources.require_unique(29).unwrap(),
            &source,
        ));
        assert!(matches!(
            raw.original_sources.require_unique(31),
            Err(ResidentError::MissingOriginalSource {
                known_origins: 0,
                ..
            })
        ));
        let typed = issued(29, &source);
        for (mut left, right) in [(raw.clone(), typed.clone()), (typed, raw.clone())] {
            left.merge(&right).unwrap();
            assert!(Arc::ptr_eq(
                &left.original_sources.require_unique(29).unwrap(),
                &source,
            ));
            assert!(matches!(
                left.original_sources.require_unique(31),
                Err(ResidentError::MissingOriginalSource {
                    known_origins: 0,
                    ..
                })
            ));
        }
        let missing_typed = ProgramProvenance::from_sites(&[site(29)]).unwrap();
        for (mut left, right) in [
            (raw.clone(), missing_typed.clone()),
            (missing_typed, raw.clone()),
        ] {
            left.merge(&right).unwrap();
            assert!(matches!(
                left.original_sources.require_unique(29),
                Err(ResidentError::MissingOriginalSource {
                    known_origins: 1,
                    ..
                })
            ));
        }
        let unknown_raw = ProgramProvenance {
            original_sources: NativeSourceCustody::unknown([29]),
            ..ProgramProvenance::default()
        };
        for (mut left, right) in [(raw.clone(), unknown_raw.clone()), (unknown_raw, raw)] {
            left.merge(&right).unwrap();
            assert!(left.sites.is_empty());
            assert!(left.authenticated_inputs.is_empty());
            assert!(matches!(
                left.original_sources.require_unique(29),
                Err(ResidentError::MissingOriginalSource {
                    known_origins: 1,
                    ..
                })
            ));
        }
    }

    #[test]
    fn foreign_metadata_owner_refuses_before_native_installation() {
        use tidepool_repr::execution_schema::testing;
        let prepared = Arc::new(testing::prepare(testing::wire_program()).unwrap());
        let make_code = || {
            super::super::turn::CompiledTurn::from_prepared(
                prepared.clone(),
                DataConTable::new(),
                Default::default(),
                vec![site(17)],
            )
            .unwrap()
        };
        let a = make_code();
        let b = make_code();
        assert!(Arc::ptr_eq(
            &a.code().provenance,
            &a.code().into_owned().provenance
        ));
        assert!(!Arc::ptr_eq(&a.code().provenance, &b.code().provenance));
        let mut resident = ResidentSession::unbootstrapped(frunk::HNil, EmptyOutput, 1024, None);
        let source = resident.state.mint_notebook_scope_with_lease(None).unwrap();
        source.original_source().validate_source_issuer().unwrap();
        resident.with_source_compiler_transaction(
            source.original_source().clone(),
            tidepool_toolchain::artifacts::CompileWorkload::Foreground,
            crate::CompilerTransactionCancellation::new(), None, |_| {},
            |resident, _| {
                let own = resident.admit_turn_code_in(
                    source.scope(), a.code(), TurnInstallationAdmission::Compilation,
                ).unwrap();
                let pending = resident.provenance_for(&own).unwrap();
                let installed = resident.install_admitted_turn(
                    own, TurnImageAcquisition::Compile, pending, None,
                ).expect("the same code owner reaches actual native installation");
                assert!(matches!(
                    installed.provenance.original_sources.require_unique(17),
                    Err(ResidentError::MissingOriginalSource { known_origins: 0, .. }),
                ), "raw prepared code gains no source origin from the live transaction");
                resident.state.prepared_mut().unwrap().unpin(installed.program);
                let own = resident.admit_turn_code_in(
                    source.scope(), a.code(), TurnInstallationAdmission::Compilation,
                ).unwrap();
                let pending = resident.provenance_for(&own).unwrap();
                let foreign = resident.admit_turn_code_in(
                    source.scope(), b.code(), TurnInstallationAdmission::Compilation,
                ).unwrap();
                let before = resident.residency();
                let compiled = tidepool_codegen::prepared_program::CompiledProgram::successful_image_compilations();
                assert!(matches!(
                    resident.install_admitted_turn(foreign, TurnImageAcquisition::Compile, pending, None),
                    Err(ResidentError::ProvenanceCodeOwnerMismatch),
                ));
                assert_eq!(resident.residency(), before);
                assert_eq!(tidepool_codegen::prepared_program::CompiledProgram::successful_image_compilations(), compiled);
            },
        ).unwrap().into_outcome().action;
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(128))]
        #[test]
        fn accumulated_site_origins_match_independent_owner_set_model(
            history in prop::collection::vec((0u64..5, 0usize..3, any::<bool>()), 1..80),
        ) {
            let mut owner = PersistentSession::new(None, 1024);
            let lexical = (0..3).map(|_| owner.mint_notebook_scope_with_lease(None).unwrap()).collect::<Vec<_>>();
            let sources = lexical.iter().map(|lease| lease.original_source().clone()).collect::<Vec<_>>();
            drop(lexical);
            owner.reap_admission_leases();
            for (index, source) in sources.iter().enumerate() {
                source.validate_source_issuer().unwrap();
                prop_assert_ne!(source.scope(), ScopeId::ROOT);
                prop_assert!(!owner.scope_tree().is_live(source.scope()));
                for previous in &sources[..index] {
                    prop_assert!(!Arc::ptr_eq(source, previous));
                }
            }
            let mut actual = ProgramProvenance::default();
            let mut model = BTreeMap::<u64, (BTreeSet<usize>, bool)>::new();
            for (site_id, source, missing) in history {
                let mut contribution = issued(site_id, &sources[source]);
                if missing {
                    contribution.original_sources.replace_origin(site_id, RuntimeSourceOrigin::Unknown(vec![sources[source].clone()]));
                }
                actual.merge(&contribution).unwrap();
                let expected = model.entry(site_id).or_default();
                expected.0.insert(source);
                expected.1 |= missing;
                let observed = actual.original_sources.lookup(model.keys().copied());
                for (site_id, (owners, unresolved)) in &model {
                    let observed = &observed[site_id];
                    let actual_owners = observed.known().iter().map(|lease| {
                        sources.iter().position(|issued| Arc::ptr_eq(issued, lease)).unwrap()
                    }).collect::<BTreeSet<_>>();
                    prop_assert_eq!(&actual_owners, owners);
                    prop_assert_eq!(observed.known().len(), owners.len());
                    match observed.require_unique(*site_id) {
                        Ok(lease) => {
                            prop_assert!(!unresolved && owners.len() == 1);
                            prop_assert!(Arc::ptr_eq(&lease, &sources[*owners.first().unwrap()]));
                        }
                        Err(ResidentError::MissingOriginalSource { known_origins, .. }) => {
                            prop_assert!(*unresolved);
                            prop_assert_eq!(known_origins, owners.len());
                        }
                        Err(ResidentError::AmbiguousOriginalSource { origins, .. }) => {
                            prop_assert!(!unresolved && owners.len() > 1);
                            prop_assert_eq!(origins, owners.len());
                        }
                        other => prop_assert!(false, "unexpected source observation: {other:?}"),
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod preview_budget_tests {
    use super::truncate_preview_at_line;
    use proptest::prelude::*;

    fn config() -> proptest::test_runner::Config {
        let mut config = proptest::test_runner::Config::default();
        if let Some(path) = option_env!("TIDEPOOL_PROPTEST_REGRESSIONS") {
            config.failure_persistence = Some(Box::new(
                proptest::test_runner::FileFailurePersistence::Direct(path),
            ));
        }
        config
    }

    proptest! {
        #![proptest_config(config())]
        #[test]
        fn arbitrary_unicode_previews_obey_the_whole_byte_budget(
            characters in prop::collection::vec(any::<char>(), 0..2048),
            budget in 0usize..8193,
        ) {
            let text: String = characters.into_iter().collect();
            let preview = truncate_preview_at_line(text.clone(), budget);
            prop_assert!(preview.len() <= budget);
            if text.len() <= budget {
                prop_assert_eq!(preview, text);
            } else if budget == 0 {
                prop_assert!(preview.is_empty());
            } else {
                // The content is an exact prefix; notices carry no invented
                // output and are included in the measured transport bytes.
                let body = if let Some((body, _)) = preview.split_once("\n[reply exceeds ") {
                    body
                } else {
                    preview.strip_suffix("[reply omitted; pollResponse]")
                        .or_else(|| preview.strip_suffix("[omitted]"))
                        .or_else(|| preview.strip_suffix('~'))
                        .expect("an explicit omission marker")
                };
                prop_assert!(text.starts_with(body));
                prop_assert_eq!(truncate_preview_at_line(preview.clone(), budget), preview);
            }
        }
    }

    #[test]
    fn reply_within_budget_renders_whole_without_a_note() {
        let reply = "Candidate {\n  candidateCommit = 3f2a\n}".to_owned();
        assert_eq!(truncate_preview_at_line(reply.clone(), 8192), reply);
    }

    #[test]
    fn reply_over_budget_is_cut_at_a_line_and_names_the_budget() {
        let line = "x".repeat(99);
        let reply = vec![line.as_str(); 100].join("\n");
        let rendered = truncate_preview_at_line(reply, 8192);
        let (body, note) = rendered.split_once("\n[").expect("a truncation note");
        assert!(rendered.len() <= 8192 && body.ends_with(&line), "{body}");
        assert_eq!(
            note,
            "reply exceeds the 8 KiB notice budget; preview truncated. \
             `pollResponse` on the retained `Response` has the complete value.]"
        );
    }

    #[test]
    fn unicode_at_the_production_limit_and_tiny_budgets_never_split_codepoints() {
        let text = format!("x{}", "λ".repeat(8192));
        for budget in [0, 1, 2, 3, 8, 9, 27, 28, 8191, 8192, usize::MAX] {
            let preview = truncate_preview_at_line(text.clone(), budget);
            assert!(preview.len() <= budget);
            if text.len() > budget && budget > 0 {
                assert!(!preview.is_empty());
            }
        }
        assert_eq!(truncate_preview_at_line("λ".into(), 1), "~");
    }
}

#[cfg(test)]
mod compiled_provenance_plan_tests {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(128))]
        #[test]
        fn immutable_plan_preserves_metadata_without_creating_input_authority(ids in prop::collection::vec(0u64..32, 0..40), copies in 1usize..8) {
            let sites = ids.into_iter().map(|site| YieldSite {
                site, origin: "PlanMetadata".into(), ordinal: 0, ty: "Int".into(),
                modules: vec![], heads: vec![], inputs: vec![], input_type_witnesses: vec![],
                reply_declaration: None, request_type_signatures: None,
            }).collect::<Vec<_>>();
            let code = crate::session::turn::CompiledTurn::from_prepared(Arc::new(tidepool_repr::execution_schema::testing::prepare(tidepool_repr::execution_schema::testing::wire_program()).unwrap()), DataConTable::new(), Default::default(), sites.clone()).unwrap().into_code();
            let plan = CompiledProvenancePlan::build(&code).unwrap();
            let expected = sites.into_iter().map(|site| (site.site, site)).collect::<BTreeMap<_, _>>();
            for _ in 0..copies {
                let observation = plan.instantiate(&Arc::default());
                prop_assert_eq!(&observation.sites, &expected);
                prop_assert!(observation.authenticated_inputs.is_empty());
                prop_assert!(observation.source_originals.is_empty());
                prop_assert!(observation.fresh_completion_sites.is_empty());
                prop_assert!(observation.completion_site_ids().is_empty());
            }
        }
    }
}

#[cfg(test)]
mod renderer_slot_tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn display_index_prunes_cold_owners_during_all_new_key_histories() {
        let mut index = OriginalDisplayIndex::default();
        for ordinal in 0u64..1024 {
            index.prune_dead();
            let mut identity = [0; 32];
            identity[..8].copy_from_slice(&ordinal.to_le_bytes());
            let owner = Arc::new(OriginalDisplayOwner {
                identity,
                display: None,
                renderers: Mutex::default(),
            });
            index.buckets.insert(identity, vec![Arc::downgrade(&owner)]);
            drop(owner);
            assert_eq!(
                index.buckets.len(),
                1,
                "cold keys cannot defer their sweep by growing the map"
            );
        }
        index.prune_dead();
        assert!(index.buckets.is_empty());
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(256))]
        #[test]
        fn renderer_slot_matches_single_producer_model(operations in prop::collection::vec(0u8..8, 1..100)) {
            let slot = RendererSlot::<usize, &'static str>::new();
            let mut producer = None;
            let mut ready = None;
            let mut terminal: Option<Arc<RendererProductionFailure<&'static str>>> = None;
            let mut waiters = Vec::new();
            for (step, operation) in operations.into_iter().enumerate() {
                match operation {
                    0 | 5 => {
                        let borrowed = slot.clone();
                        match borrowed.acquire() {
                            RendererAccess::Produce(lease) => {
                                prop_assert!(producer.is_none() && ready.is_none() && terminal.is_none());
                                producer = Some(lease);
                            }
                            RendererAccess::Wait(waiter) => {
                                prop_assert!(producer.is_some() && ready.is_none() && terminal.is_none());
                                waiters.push(waiter);
                            }
                            RendererAccess::Ready(value) => prop_assert_eq!(Some(*value), ready),
                            RendererAccess::Terminal(failure) => {
                                let expected = terminal.as_ref().expect("model terminal state");
                                prop_assert!(Arc::ptr_eq(&failure, expected));
                            },
                        }
                    }
                    1 => { drop(producer.take()); }
                    2 => if let Some(lease) = producer.take() {
                        let published = lease.publish(step);
                        ready = Some(step);
                        prop_assert_eq!(*published, step);
                    },
                    3 => { waiters.pop(); }
                    4 => {
                        let state = slot.state.lock();
                        match &*state {
                            RendererSlotState::Empty => prop_assert!(producer.is_none() && ready.is_none() && terminal.is_none()),
                            RendererSlotState::Compiling => prop_assert!(producer.is_some() && ready.is_none() && terminal.is_none()),
                            RendererSlotState::Ready(value) => prop_assert_eq!(Some(**value), ready),
                            RendererSlotState::Terminal(failure) => {
                                let expected = terminal.as_ref().expect("model terminal state");
                                prop_assert!(Arc::ptr_eq(failure, expected));
                            },
                        }
                    }
                    6 | 7 => if let Some(mut lease) = producer.take() {
                        let outcome = crate::settle_compiler_transaction_cancellable_for_workload(
                            tidepool_toolchain::artifacts::CompileWorkload::Foreground,
                            crate::CompilerTransactionCancellation::new(),
                            |_| {},
                            |report| {
                                lease.begin_native().unwrap();
                                PreparedRenderer::prepare(|| {
                                    if operation == 7 {
                                        report(crate::CompilerTransactionClose::Unconfirmed(
                                            tidepool_extract_cmd::CompilerTransactionCloseEvidence::new(
                                                tidepool_extract_cmd::CompilerTransactionCloseReason::FailedRequest,
                                                tidepool_extract_cmd::CompilerTransactionRetirement::DaemonUnobserved { disconnect: None },
                                            ),
                                        ));
                                    }
                                    Err::<usize, _>("generated compile failure")
                                }).map_err(|_| "missing owner")
                            },
                        );
                        let failure = lease.settle_native(outcome).unwrap_err();
                        if operation == 6 {
                            prop_assert!(matches!(failure.as_ref(), RendererProductionFailure::Compile("generated compile failure")));
                        } else {
                            prop_assert!(matches!(failure.as_ref(), RendererProductionFailure::CloseUnconfirmed {
                                action_error: Some("generated compile failure"), ..
                            }), "terminal failure retains the issued primary action");
                            terminal = Some(failure);
                        }
                    },
                    _ => unreachable!(),
                }
                if let Some(expected) = &terminal {
                    for waiter in &waiters {
                        prop_assert!(Arc::ptr_eq(expected, &waiter.failure().expect("retained terminal observation")));
                    }
                }
            }
        }
    }

    #[tokio::test]
    async fn renderer_waiter_loss_retry_and_ready_release() {
        let slot = RendererSlot::<usize, &'static str>::new();
        let RendererAccess::Produce(mut first) = slot.acquire() else {
            panic!("first producer")
        };
        let RendererAccess::Wait(abandoned) = slot.acquire() else {
            panic!("observer")
        };
        drop(abandoned);
        let RendererAccess::Wait(waiter) = slot.acquire() else {
            panic!("remaining observer")
        };
        let first_outcome = crate::settle_compiler_transaction_cancellable(
            crate::CompilerTransactionCancellation::new(),
            |_| {},
            || {
                first.begin_native().unwrap();
                Ok::<_, &'static str>(
                    PreparedRenderer::prepare(|| Err::<usize, _>("failed specialization")).unwrap(),
                )
            },
        );
        assert!(matches!(
            first.settle_native(first_outcome).unwrap_err().as_ref(),
            RendererProductionFailure::Compile("failed specialization")
        ));
        let RendererAccess::Produce(mut second) = waiter.wait().await else {
            panic!("retry producer")
        };
        let RendererAccess::Wait(waiter) = slot.acquire() else {
            panic!("second observer")
        };
        let second_outcome = crate::settle_compiler_transaction_cancellable(
            crate::CompilerTransactionCancellation::new(),
            |_| {},
            || {
                second.begin_native().unwrap();
                Ok::<_, &'static str>(
                    PreparedRenderer::prepare(|| Ok::<_, &'static str>(42)).unwrap(),
                )
            },
        );
        let published = second
            .settle_native(second_outcome)
            .unwrap_or_else(|_| panic!("matching compiler owner must publish"));
        let RendererAccess::Ready(observed) = waiter.wait().await else {
            panic!("sealed result")
        };
        assert!(Arc::ptr_eq(&published, &observed));
        let weak_slot = Arc::downgrade(&slot);
        let weak_result = Arc::downgrade(&published);
        drop(slot);
        assert!(weak_slot.upgrade().is_none());
        drop(published);
        assert!(weak_result.upgrade().is_some());
        drop(observed);
        assert!(weak_result.upgrade().is_none());
    }

    #[tokio::test]
    async fn renderer_unconfirmed_native_settlement_never_retries() {
        for primary_failure in [false, true] {
            let slot = RendererSlot::<usize, &'static str>::new();
            let RendererAccess::Produce(mut producer) = slot.acquire() else {
                panic!("first producer")
            };
            let RendererAccess::Wait(waiter) = slot.acquire() else {
                panic!("waiter")
            };
            let outcome = crate::settle_compiler_transaction_cancellable_for_workload(
                tidepool_toolchain::artifacts::CompileWorkload::Foreground,
                crate::CompilerTransactionCancellation::new(),
                |_| {},
                |report| {
                    producer.begin_native().unwrap();
                    PreparedRenderer::prepare(|| {
                        report(crate::CompilerTransactionClose::Unconfirmed(
                            tidepool_extract_cmd::CompilerTransactionCloseEvidence::new(
                                tidepool_extract_cmd::CompilerTransactionCloseReason::FailedRequest,
                                tidepool_extract_cmd::CompilerTransactionRetirement::DaemonUnobserved {
                                    disconnect: None,
                                },
                            ),
                        ));
                        if primary_failure { Err("primary native failure") } else { Ok(42) }
                    }).map_err(|_| "missing compiler owner")
                },
            );
            let failure = producer.settle_native(outcome).unwrap_err();
            let RendererProductionFailure::CloseUnconfirmed {
                close,
                action_error,
            } = failure.as_ref()
            else {
                panic!("uncertain native close must refuse publication and retry");
            };
            assert!(matches!(
                close,
                crate::CompilerTransactionClose::Unconfirmed(_)
            ));
            assert_eq!(
                *action_error,
                primary_failure.then_some("primary native failure")
            );
            let RendererAccess::Terminal(waited) = waiter.wait().await else {
                panic!("current observer must retain terminal failure");
            };
            let RendererAccess::Terminal(later) = slot.acquire() else {
                panic!("later observer must not create a new producer");
            };
            assert!(Arc::ptr_eq(&failure, &waited));
            assert!(Arc::ptr_eq(&failure, &later));
        }
    }

    #[tokio::test]
    async fn renderer_unissued_action_error_refuses_retry_and_wakes_waiters() {
        let slot = RendererSlot::<usize, &'static str>::new();
        let RendererAccess::Produce(mut producer) = slot.acquire() else {
            panic!("producer")
        };
        let RendererAccess::Wait(waiter) = slot.acquire() else {
            panic!("waiter")
        };
        let outcome = crate::settle_compiler_transaction_cancellable(
            crate::CompilerTransactionCancellation::new(),
            |_| {},
            || {
                producer.begin_native().unwrap();
                Err::<PreparedRenderer<Result<usize, &'static str>>, _>("unissued native error")
            },
        );
        let failure = producer.settle_native(outcome).unwrap_err();
        let RendererProductionFailure::Publication {
            error,
            close,
            action_error,
        } = failure.as_ref()
        else {
            panic!("an unissued error cannot authorize a renderer retry");
        };
        assert_eq!(
            *error,
            crate::CompilerTransactionPublicationError::MissingOwner
        );
        assert_eq!(*close, crate::CompilerTransactionClose::NotStarted);
        assert_eq!(*action_error, Some("unissued native error"));
        let RendererAccess::Terminal(waited) = waiter.wait().await else {
            panic!("current observer must retain terminal failure");
        };
        let RendererAccess::Terminal(later) = slot.acquire() else {
            panic!("later observer must not create a new producer");
        };
        assert!(Arc::ptr_eq(&failure, &waited));
        assert!(Arc::ptr_eq(&failure, &later));
    }

    #[tokio::test]
    async fn renderer_reassociated_preparation_refuses_and_wakes_waiters() {
        for (primary_failure, begin_fresh) in
            [(false, false), (true, false), (false, true), (true, true)]
        {
            let slot = RendererSlot::<usize, &'static str>::new();
            let RendererAccess::Produce(mut producer) = slot.acquire() else {
                panic!("producer")
            };
            let RendererAccess::Wait(waiter) = slot.acquire() else {
                panic!("waiter")
            };
            let original = crate::settle_compiler_transaction_cancellable_for_workload(
                tidepool_toolchain::artifacts::CompileWorkload::Foreground,
                crate::CompilerTransactionCancellation::new(),
                |_| {},
                |report| {
                    if !begin_fresh {
                        producer.begin_native().unwrap();
                    }
                    report(crate::CompilerTransactionClose::Unconfirmed(
                        tidepool_extract_cmd::CompilerTransactionCloseEvidence::new(
                            tidepool_extract_cmd::CompilerTransactionCloseReason::FailedRequest,
                            tidepool_extract_cmd::CompilerTransactionRetirement::DaemonUnobserved {
                                disconnect: None,
                            },
                        ),
                    ));
                    Ok::<_, &'static str>(
                        PreparedRenderer::prepare(|| {
                            if primary_failure {
                                Err("original native failure")
                            } else {
                                Ok(42)
                            }
                        })
                        .unwrap(),
                    )
                },
            );
            assert!(matches!(
                original.close(),
                crate::CompilerTransactionClose::Unconfirmed(_)
            ));
            let reassociated = crate::settle_compiler_transaction_cancellable(
                crate::CompilerTransactionCancellation::new(),
                |_| {},
                || {
                    if begin_fresh {
                        producer.begin_native().unwrap();
                    } else {
                        assert_eq!(
                            producer.begin_native(),
                            Err(crate::CompilerTransactionPublicationError::DifferentOwner,)
                        );
                    }
                    original.into_outcome().action
                },
            );
            assert_eq!(
                *reassociated.close(),
                crate::CompilerTransactionClose::NotStarted
            );
            let failure = producer.settle_native(reassociated).unwrap_err();
            let RendererProductionFailure::Publication {
                error,
                close,
                action_error,
            } = failure.as_ref()
            else {
                panic!("another owner must refuse publication");
            };
            assert_eq!(
                *error,
                crate::CompilerTransactionPublicationError::DifferentOwner
            );
            assert_eq!(*close, crate::CompilerTransactionClose::NotStarted);
            assert_eq!(
                *action_error,
                primary_failure.then_some("original native failure")
            );
            let RendererAccess::Terminal(waited) = waiter.wait().await else {
                panic!("current observer must retain terminal failure");
            };
            let RendererAccess::Terminal(later) = slot.acquire() else {
                panic!("later observer must not create a new producer");
            };
            assert!(Arc::ptr_eq(&failure, &waited));
            assert!(Arc::ptr_eq(&failure, &later));
        }
    }

    #[tokio::test]
    async fn renderer_actual_retirement_retains_terminal_cause_for_observers() {
        tidepool_testing::eval_harness::require_extract();
        let slot = RendererSlot::<usize, crate::CompileError>::new();
        let RendererAccess::Produce(mut producer) = slot.acquire() else {
            panic!("producer")
        };
        let RendererAccess::Wait(waiter) = slot.acquire() else {
            panic!("current observer")
        };
        let cancellation = crate::CompilerTransactionCancellation::new();
        let before = tidepool_extract_cmd::extract_spawn_count();
        let outcome = crate::settle_compiler_transaction_cancellable_for_workload(
            tidepool_toolchain::artifacts::CompileWorkload::Foreground,
            cancellation.clone(),
            |_| {},
            |report| {
                producer.begin_native().unwrap();
                let prepared = PreparedRenderer::prepare(|| {
                    crate::compile_haskell(
                        "module RendererEnd where\nrenderer = (42 :: Int)\n",
                        "renderer",
                        &[],
                        report,
                    )
                    .map(|_| 42)
                })
                .unwrap();
                assert!(
                    prepared.value.is_ok(),
                    "the actual compiler response must precede cancellation: {:?}",
                    prepared.value
                );
                cancellation.cancel();
                Ok::<_, crate::CompileError>(prepared)
            },
        );
        let close = outcome.close().clone();
        assert!(
            matches!(close, crate::CompilerTransactionClose::Retired(_)),
            "actual cancellation after compiler response must retain retirement: {close:?}"
        );
        assert!(close.resources_retired());
        let failure = producer.settle_native(outcome).unwrap_err();
        assert!(
            matches!(failure.as_ref(), RendererProductionFailure::CloseUnconfirmed {
                close: observed, action_error: None,
            } if observed == &close)
        );
        let RendererAccess::Terminal(waited) = waiter.wait().await else {
            panic!("retired producer observer")
        };
        let RendererAccess::Terminal(later) = slot.acquire() else {
            panic!("retired production must never admit another producer");
        };
        assert!(Arc::ptr_eq(&failure, &waited));
        assert!(Arc::ptr_eq(&failure, &later));
        assert_eq!(tidepool_extract_cmd::extract_spawn_count() - before, 1);
    }
    #[test]
    fn renderer_idle_producer_loss_allows_retry_without_terminal_evidence() {
        let slot = RendererSlot::<usize, &'static str>::new();
        let RendererAccess::Produce(producer) = slot.acquire() else {
            panic!("producer")
        };
        let observer = producer.waiter();
        let unwind = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
            let _producer = producer;
            panic!("producer disappeared before native work");
        }));
        assert!(unwind.is_err());
        assert!(observer.failure().is_none());
        assert!(matches!(slot.acquire(), RendererAccess::Produce(_)));
    }

    #[tokio::test]
    async fn renderer_native_panic_cannot_publish_retry() {
        let slot = RendererSlot::<usize, &'static str>::new();
        let RendererAccess::Produce(mut producer) = slot.acquire() else {
            panic!("first producer")
        };
        let RendererAccess::Wait(waiter) = slot.acquire() else {
            panic!("waiter")
        };
        let producer_observer = producer.waiter();
        assert!(producer_observer.failure().is_none());
        let observed_origin = Arc::new(Mutex::new(None));
        let started_origin = observed_origin.clone();
        let unwind = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            crate::settle_compiler_transaction_cancellable(
                crate::CompilerTransactionCancellation::new(),
                |_| {},
                move || {
                    producer.begin_native().unwrap();
                    *started_origin.lock() = crate::CompilerTransactionOrigin::current();
                    panic!("native producer unwind");
                },
            )
        }));
        assert!(unwind.is_err());
        let RendererAccess::Terminal(waited) = waiter.wait().await else {
            panic!("current observer must retain producer loss");
        };
        let RendererAccess::Terminal(later) = slot.acquire() else {
            panic!("later observer must not create a new producer");
        };
        let RendererProductionFailure::ProducerLost { origin } = waited.as_ref() else {
            panic!("producer loss must not invent compiler settlement");
        };
        assert_eq!(Some(origin), observed_origin.lock().as_ref());
        assert!(Arc::ptr_eq(&waited, &later));
        assert!(Arc::ptr_eq(&waited, &producer_observer.failure().unwrap()));
    }
}

#[cfg(test)]
mod tool_presentation_failure_tests {
    use super::*;

    #[test]
    fn authored_presentation_failure_excludes_integrity_resource_and_cancellation() {
        use tidepool_codegen::{
            host_fns::RuntimeError as Cause, machine_state::MachineFailure,
            prepared_program::ExecutionError,
        };
        for (cause, authored) in [
            (Cause::UserErrorMsg("presenter exploded".into()), true),
            (Cause::Undefined, true),
            (Cause::Cancelled, false),
            (Cause::HeapOverflow, false),
            (Cause::StackOverflow, false),
            (Cause::NullFunPtr, false),
        ] {
            let disposition = cause.machine_disposition();
            let error = ResidentError::Prepared(PreparedRuntimeError::Run(
                ExecutionError::Runtime(MachineFailure { cause, disposition }),
            ));
            assert_eq!(
                error.failure_facts().fallback()
                    == crate::failclass::FailureFallback::AuthoredRuntime,
                authored
            );
        }
    }
}

#[cfg(test)]
mod checkpoint_scope_cleanup_tests {
    use super::*;
    use tidepool_repr::SessionId;

    #[derive(Clone)]
    struct EmptyOutput;
    impl OutputSink for EmptyOutput {
        fn drain(&self) -> Vec<String> {
            Vec::new()
        }
        fn snapshot(&self) -> Vec<String> {
            Vec::new()
        }
    }

    fn no_library() -> ResidentSession<frunk::HNil, EmptyOutput> {
        ResidentSession::unbootstrapped(frunk::HNil, EmptyOutput, 1024, None)
    }

    #[test]
    fn library_free_checkpoint_disposal_is_affine_and_requires_its_stored_owner_epoch() {
        let mut session = no_library();
        let captured = session.capture_checkpoint_scope(ScopeId::ROOT).unwrap();
        let a = captured.captured_scope();
        let b = captured.retained_capsule().scope();
        assert_ne!(a, b);
        assert!(session.state.scope_tree().is_live(a));
        assert!(session.state.scope_tree().is_live(b));
        let mut disposal = captured.into_disposal();
        session.outstanding_custody();
        assert!(
            session.state.scope_tree().is_live(a),
            "dropping B cannot dispose A"
        );
        assert!(!session.state.scope_tree().is_live(b));
        let stamp = disposal.owner_stamp().clone();
        let mut foreign = no_library();
        assert!(matches!(
            foreign.with_cleanup_owner(SessionId(7), &stamp, |_| ()),
            Err(ResidentError::CleanupOwnerMismatch)
        ));
        session
            .with_cleanup_owner(SessionId(7), &stamp, |cleanup| {
                cleanup.retire_checkpoint_scope(&mut disposal)
            })
            .unwrap()
            .unwrap();
        assert_eq!(disposal.retirement_receipt().unwrap().scopes_retired, 1);
        assert!(!session.state.scope_tree().is_live(a));
        let receipt = disposal.retirement_receipt();
        session
            .with_cleanup_owner(SessionId(7), &stamp, |cleanup| {
                cleanup.retire_checkpoint_scope(&mut disposal)
            })
            .unwrap()
            .unwrap();
        assert_eq!(disposal.retirement_receipt(), receipt);

        let captured = session.capture_checkpoint_scope(ScopeId::ROOT).unwrap();
        let a = captured.captured_scope();
        let mut stale = captured.into_disposal();
        let stale_stamp = stale.owner_stamp().clone();
        session
            .state
            .invalidate_execution_admissions_after_owner_transfer(1);
        let mut entered = false;
        assert!(matches!(
            session.with_cleanup_owner(SessionId(7), &stale_stamp, |cleanup| {
                entered = true;
                cleanup.retire_checkpoint_scope(&mut stale)
            }),
            Err(ResidentError::CleanupOwnerMismatch)
        ));
        assert!(!entered);
        assert!(stale.retirement_receipt().is_none());
        assert!(session.state.scope_tree().is_live(a));
    }

    #[test]
    fn dropping_unconsumed_checkpoint_disposal_never_queues_token_root_retirement() {
        let mut session = no_library();
        let captured = session.capture_checkpoint_scope(ScopeId::ROOT).unwrap();
        let a = captured.captured_scope();
        let b = captured.retained_capsule().scope();
        drop(captured);
        session.outstanding_custody();
        assert!(session.state.scope_tree().is_live(a));
        assert!(!session.state.scope_tree().is_live(b));
        session.retire_scope(a);
    }
}

#[cfg(test)]
#[path = "inspection_residency_tests.rs"]
mod inspection_residency_tests;
