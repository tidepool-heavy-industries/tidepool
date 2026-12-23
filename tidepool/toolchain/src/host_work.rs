//! Cooperative interruption of host work in the owning compiler scope.

use std::io::{self, Read};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

/// Producer work in the compiler-input preparation path. These observations
/// carry no compiler, selection or runtime authority.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(usize)]
pub enum HostWorkCounter {
    CompileViewCapture,
    CompileViewBuild,
    CompileViewDigestInputByte,
    InjectedValueVisit,
    ValueInterfaceCapture,
    ReachableValueVisit,
    InspectionInputCapture,
    ActorCompileViewCapture,
    ActorSourcePrepare,
    PreparedInjectedNameVisit,
    WorldKeyFactRead,
    WorldBorrowHit,
    WorldEnsureResidentProbe,
    WorldEnsureResidentHit,
    WorldEnsureNeedsAcquisition,
    WorldEnsureComplete,
    WorldEnsureCompleteReady,
    ColdBootstrap,
    RetainedValueSupportMerge,
    RetainedLexicalRowCopy,
    ColdWorldBuilderRowVisit,
    ColdWorldCompilerBasisCapture,
    SemanticArtifactRowVisit,
    ArtifactReadRowVisit,
    ArtifactMetadataRowVisit,
    InputProjectionBindingVisit,
    InputProjectionProofVisit,
    /// Raw dependency edges scanned while projecting acquired compiler proofs.
    InputProjectionProofEdgeVisit,
    /// Raw edges examined when deriving an immutable proof ancestor index.
    ScopeProofDependencyEdgeVisit,
    /// Entries visited in an already issued immutable proof ancestor index.
    ScopeProofCachedAncestorVisit,
    InputProjectionClosureNode,
    InputProjectionClosureEdge,
    DemandSemanticRoleVisit,
    DemandNativeAvailabilityVisit,
    DemandNativeGroupVisit,
    CompilerMetadataSnapshot,
    SemanticEncoding,
    SemanticEncodedByte,
    SemanticDigestInputByte,
    ScopeEncodedByte,
    InputFdEnumeration,
    InputFdSelectedRowVisit,
    InputFdSliceVisit,
    /// Physical graph entries examined or digest lookups attempted, including misses.
    MaterializationGraphVisit,
    /// Enumerations of exact execution bindings for physical input selection.
    NativeExecutionSelection,
    MaterializationCacheVisit,
    MaterializationCacheEntryVisit,
    TypeRowOwnerVisit,
    TypeRowLookup,
    /// Distinct selected graph transports found during FD enumeration.
    /// Unrelated retained graphs are not included.
    InputFdSelectedGraphTransport,
    InputFdMetadataVisit,
    InputFdExport,
    InputArenaMaterialization,
    InputArenaPayloadByte,
    ColdSourceFile,
    ColdSourceByte,
    CellItemVisit,
    PreparedInputByte,
    DeclarationProjection,
    ValueSupportLexicalRow,
    RetainedSourceImplementation,
    CompletedPrefixVisit,
    CompletedBinderVisit,
    CellStageVisit,
    ValueCapture,
    SupportClose,
    CompilerOutputSupportConstruction,
    NativeCandidateIndexConstruction,
    WorldProjectedGroupReuse,
    WorldPackageBodyReuse,
    WorldPackageRelationRowReuse,
    WorldPackageProductReuse,
    WorldPackageImportReuse,
    WorldPackageOccurrenceReuse,
    WorldSupportReceiptModuleReuse,
    WorldSupportProofModuleReuse,
    WorldSupportProofGroupReuse,
    WorldSupportGraphGroupReuse,
    OriginalNativeProductByteCopy,
    DeclarationContextFinish,
    CompletionCustodyFold,
    /// Actual exact-snapshot closure walks, including unsuccessful walks.
    ExactSelectionWalkVisit,
    ExactSelectionSeedVisit,
    ExactSelectionNodeVisit,
    ExactSelectionEdgeVisit,
    ExactSelectionDuplicateVisit,
    ScopeProofWalkVisit,
    ScopeProofRootVisit,
    ScopeProofVisit,
    ScopeProofDuplicateVisit,
    SnapshotParentScopeRowVisit,
    SnapshotParentRootRowVisit,
    SnapshotParentCustodyRowVisit,
    ArtifactViewConstruction,
    /// Registry slots examined by the existing new-view pruning pass.
    ArtifactViewRegistryVisit,
    OrderedCustodyPush,
    OrderedCustodyTopologyVisit,
    OrderedCustodyTopologyReuse,
    OrderedCustodyFinish,
    /// Exact reach, including inherited children and repeated incoming edges.
    NativeClosureDemandNodeVisit,
    NativeClosureDemandEdgeVisit,
    /// Previously issued nodes and internal child edges retained on this demand.
    NativeClosureReuseNode,
    NativeClosureReuseEdge,
    /// Exact inherited closure owners adopted and interior members visited.
    NativeClosureWholeOwnerReuse,
    NativeClosureInheritedInteriorVisit,
    /// Construction passes and edge validation or selector issuance.
    NativeClosureConstructionNodeVisit,
    NativeClosureConstructionEdgeVisit,
    /// Exact target demand and the transitive closure retained after linking.
    NativeTargetSelectedHomeGroup,
    NativeTargetLinkedHomeOccurrence,
    NativeTargetLinkedPackageOccurrence,
    NativeInheritedHomeContribution,
    NativeInheritedPackageContribution,
    /// Planned occurrences submitted to the SCC linker or matched to held code.
    NativeCodeLinkOccurrence,
    NativeCodeReuseHomeOccurrence,
    NativeCodeReusePackageOccurrence,
    /// Operation-local acquired occurrence traversal, separate from custody merging.
    NativeOccurrenceRootVisit,
    NativeOccurrenceOwnerVisit,
    NativeOccurrenceNodeVisit,
    NativeOccurrenceEdgeVisit,
    NativeOccurrenceDuplicateVisit,
    /// Distinct dependency images requested from the registry for an installation.
    NativeDependencyImageRequest,
    /// Acquired groups whose live instance stopped installation descent.
    NativeSlotAnchorHit,
    /// Package acquisitions assigned fresh source custody by installation.
    NativePackageSourceSelection,
    NativeApplySupportPrepared,
    NativeApplySupportPinned,

    /// Input bytes submitted to verification, including unsupported CID refusals;
    /// this is not a count of bytes actually hashed.
    FrontierVerificationInputByte,
    /// Input bytes submitted to decoding, including pre-decode budget refusals;
    /// this is not a count of successfully decoded bytes.
    FrontierDecodeInputByte,
    FrontierIssuedScopeLeaf,
    FrontierIssuedScopeByte,
    /// Pending immutable blocks read after the recovery store's readiness check.
    RecoveryPendingBlockHit,
    /// Block reads delegated to the recovery store after the pending-map lookup.
    RecoveryStoredBlockRead,
    /// Encoded native maps carried from their immutable issuing owner.
    RecoveryNativeMapReceiptAdoption,
    /// Native map frontier blocks and bytes offered to the destination store.
    RecoveryNativeMapBlockOffer,
    RecoveryNativeMapByteOffer,
    /// Admission graph counts summed across observed traversals, not standing size.
    /// Edges connect prerequisites of the same kind; lexical originals are source roots.
    SourceDagNode,
    SourceDagEdge,
    SourceDagDuplicate,
    SourceDagMembershipComparison,
    LexicalDagNode,
    LexicalDagEdge,
    LexicalDagDuplicate,
    LexicalDagMembershipComparison,
    GateDagNode,
    GateDagEdge,
    GateDagDuplicate,
    GateDagMembershipComparison,
    /// Diagnostic budget: distinct phase aggregates omitted after 256 keys.
    PhaseAggregateOverflow,
}

const HOST_WORK_COUNTERS: usize = HostWorkCounter::PhaseAggregateOverflow as usize + 1;

impl HostWorkCounter {
    pub const ALL: [Self; HOST_WORK_COUNTERS] = [
        Self::CompileViewCapture,
        Self::CompileViewBuild,
        Self::CompileViewDigestInputByte,
        Self::InjectedValueVisit,
        Self::ValueInterfaceCapture,
        Self::ReachableValueVisit,
        Self::InspectionInputCapture,
        Self::ActorCompileViewCapture,
        Self::ActorSourcePrepare,
        Self::PreparedInjectedNameVisit,
        Self::WorldKeyFactRead,
        Self::WorldBorrowHit,
        Self::WorldEnsureResidentProbe,
        Self::WorldEnsureResidentHit,
        Self::WorldEnsureNeedsAcquisition,
        Self::WorldEnsureComplete,
        Self::WorldEnsureCompleteReady,
        Self::ColdBootstrap,
        Self::RetainedValueSupportMerge,
        Self::RetainedLexicalRowCopy,
        Self::ColdWorldBuilderRowVisit,
        Self::ColdWorldCompilerBasisCapture,
        Self::SemanticArtifactRowVisit,
        Self::ArtifactReadRowVisit,
        Self::ArtifactMetadataRowVisit,
        Self::InputProjectionBindingVisit,
        Self::InputProjectionProofVisit,
        Self::InputProjectionProofEdgeVisit,
        Self::ScopeProofDependencyEdgeVisit,
        Self::ScopeProofCachedAncestorVisit,
        Self::InputProjectionClosureNode,
        Self::InputProjectionClosureEdge,
        Self::DemandSemanticRoleVisit,
        Self::DemandNativeAvailabilityVisit,
        Self::DemandNativeGroupVisit,
        Self::CompilerMetadataSnapshot,
        Self::SemanticEncoding,
        Self::SemanticEncodedByte,
        Self::SemanticDigestInputByte,
        Self::ScopeEncodedByte,
        Self::InputFdEnumeration,
        Self::InputFdSelectedRowVisit,
        Self::InputFdSliceVisit,
        Self::MaterializationGraphVisit,
        Self::NativeExecutionSelection,
        Self::MaterializationCacheVisit,
        Self::MaterializationCacheEntryVisit,
        Self::TypeRowOwnerVisit,
        Self::TypeRowLookup,
        Self::InputFdSelectedGraphTransport,
        Self::InputFdMetadataVisit,
        Self::InputFdExport,
        Self::InputArenaMaterialization,
        Self::InputArenaPayloadByte,
        Self::ColdSourceFile,
        Self::ColdSourceByte,
        Self::CellItemVisit,
        Self::PreparedInputByte,
        Self::DeclarationProjection,
        Self::ValueSupportLexicalRow,
        Self::RetainedSourceImplementation,
        Self::CompletedPrefixVisit,
        Self::CompletedBinderVisit,
        Self::CellStageVisit,
        Self::ValueCapture,
        Self::SupportClose,
        Self::CompilerOutputSupportConstruction,
        Self::NativeCandidateIndexConstruction,
        Self::WorldProjectedGroupReuse,
        Self::WorldPackageBodyReuse,
        Self::WorldPackageRelationRowReuse,
        Self::WorldPackageProductReuse,
        Self::WorldPackageImportReuse,
        Self::WorldPackageOccurrenceReuse,
        Self::WorldSupportReceiptModuleReuse,
        Self::WorldSupportProofModuleReuse,
        Self::WorldSupportProofGroupReuse,
        Self::WorldSupportGraphGroupReuse,
        Self::OriginalNativeProductByteCopy,
        Self::DeclarationContextFinish,
        Self::CompletionCustodyFold,
        Self::ExactSelectionWalkVisit,
        Self::ExactSelectionSeedVisit,
        Self::ExactSelectionNodeVisit,
        Self::ExactSelectionEdgeVisit,
        Self::ExactSelectionDuplicateVisit,
        Self::ScopeProofWalkVisit,
        Self::ScopeProofRootVisit,
        Self::ScopeProofVisit,
        Self::ScopeProofDuplicateVisit,
        Self::SnapshotParentScopeRowVisit,
        Self::SnapshotParentRootRowVisit,
        Self::SnapshotParentCustodyRowVisit,
        Self::ArtifactViewConstruction,
        Self::ArtifactViewRegistryVisit,
        Self::OrderedCustodyPush,
        Self::OrderedCustodyTopologyVisit,
        Self::OrderedCustodyTopologyReuse,
        Self::OrderedCustodyFinish,
        Self::NativeClosureDemandNodeVisit,
        Self::NativeClosureDemandEdgeVisit,
        Self::NativeClosureReuseNode,
        Self::NativeClosureReuseEdge,
        Self::NativeClosureWholeOwnerReuse,
        Self::NativeClosureInheritedInteriorVisit,
        Self::NativeClosureConstructionNodeVisit,
        Self::NativeClosureConstructionEdgeVisit,
        Self::NativeTargetSelectedHomeGroup,
        Self::NativeTargetLinkedHomeOccurrence,
        Self::NativeTargetLinkedPackageOccurrence,
        Self::NativeInheritedHomeContribution,
        Self::NativeInheritedPackageContribution,
        Self::NativeCodeLinkOccurrence,
        Self::NativeCodeReuseHomeOccurrence,
        Self::NativeCodeReusePackageOccurrence,
        Self::NativeOccurrenceRootVisit,
        Self::NativeOccurrenceOwnerVisit,
        Self::NativeOccurrenceNodeVisit,
        Self::NativeOccurrenceEdgeVisit,
        Self::NativeOccurrenceDuplicateVisit,
        Self::NativeDependencyImageRequest,
        Self::NativeSlotAnchorHit,
        Self::NativePackageSourceSelection,
        Self::NativeApplySupportPrepared,
        Self::NativeApplySupportPinned,
        Self::FrontierVerificationInputByte,
        Self::FrontierDecodeInputByte,
        Self::FrontierIssuedScopeLeaf,
        Self::FrontierIssuedScopeByte,
        Self::RecoveryPendingBlockHit,
        Self::RecoveryStoredBlockRead,
        Self::RecoveryNativeMapReceiptAdoption,
        Self::RecoveryNativeMapBlockOffer,
        Self::RecoveryNativeMapByteOffer,
        Self::SourceDagNode,
        Self::SourceDagEdge,
        Self::SourceDagDuplicate,
        Self::SourceDagMembershipComparison,
        Self::LexicalDagNode,
        Self::LexicalDagEdge,
        Self::LexicalDagDuplicate,
        Self::LexicalDagMembershipComparison,
        Self::GateDagNode,
        Self::GateDagEdge,
        Self::GateDagDuplicate,
        Self::GateDagMembershipComparison,
        Self::PhaseAggregateOverflow,
    ];
}

thread_local! {
    static HOST_WORK: std::cell::RefCell<Vec<Arc<HostWorkObservation>>> = const {
        std::cell::RefCell::new(Vec::new())
    };
}

/// One explicitly observed synchronous compiler-input operation. Call `scope`
/// at each existing machine/blocking boundary when the operation moves threads.
/// Inactive production paths do not retain an observer or update atomics.
#[derive(Debug)]
pub struct HostWorkObservation {
    counts: [AtomicU64; HOST_WORK_COUNTERS],
    phases: std::sync::Mutex<
        std::collections::BTreeMap<(&'static str, &'static str), HostPhaseAggregate>,
    >,
}

impl HostWorkObservation {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            counts: std::array::from_fn(|_| AtomicU64::new(0)),
            phases: Default::default(),
        })
    }

    pub fn when_timing_enabled() -> Option<Arc<Self>> {
        tracing::enabled!(target: "exomonad_harness::timing", tracing::Level::DEBUG).then(Self::new)
    }

    pub(crate) fn enter(self: &Arc<Self>) -> HostWorkScope {
        HOST_WORK.with(|active| active.borrow_mut().push(Arc::clone(self)));
        HostWorkScope {
            _same_thread: std::marker::PhantomData,
        }
    }

    pub fn scope<T>(self: &Arc<Self>, action: impl FnOnce() -> T) -> T {
        let _scope = self.enter();
        action()
    }

    pub(crate) fn summary_json(&self) -> (String, String) {
        let phases: Vec<_> = self
            .phases
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .values()
            .cloned()
            .collect();
        let snapshot = self.snapshot();
        let work: std::collections::BTreeMap<_, _> = HostWorkCounter::ALL
            .into_iter()
            .map(|counter| (format!("{counter:?}"), snapshot.get(counter)))
            .collect();
        (
            serde_json::to_string(&phases).expect("primitive phase observations"),
            serde_json::to_string(&work).expect("primitive work counters"),
        )
    }

    pub fn snapshot(&self) -> HostWorkSnapshot {
        HostWorkSnapshot {
            counts: std::array::from_fn(|index| self.counts[index].load(Ordering::Relaxed)),
        }
    }
}

pub(crate) struct HostWorkScope {
    _same_thread: std::marker::PhantomData<std::rc::Rc<()>>,
}

impl Drop for HostWorkScope {
    fn drop(&mut self) {
        HOST_WORK.with(|active| {
            active.borrow_mut().pop();
        });
    }
}

#[derive(Clone, Debug, serde::Serialize)]
struct HostPhaseAggregate {
    sequence: &'static str,
    phase: &'static str,
    count: u64,
    wall_ns: u64,
    thread_cpu_ns: Option<u64>,
    complete: u64,
    error: u64,
    early_exit: u64,
    panic: u64,
}

#[doc(hidden)]
pub fn has_observer() -> bool {
    HOST_WORK.with(|active| !active.borrow().is_empty())
}

pub(crate) fn record_phase(
    sequence: &'static str,
    phase: &'static str,
    outcome: crate::timing::InvocationOutcome,
    wall_ns: u64,
    thread_cpu_ns: Option<u64>,
) {
    HOST_WORK.with(|active| {
        let active = active.borrow();
        for (index, observer) in active.iter().enumerate() {
            if active[..index]
                .iter()
                .any(|previous| Arc::ptr_eq(previous, observer))
            {
                continue;
            }
            let mut phases = observer.phases.lock().unwrap_or_else(|e| e.into_inner());
            // This is an observability budget, independent of valid program size.
            if phases.len() >= 256 && !phases.contains_key(&(sequence, phase)) {
                observer.counts[HostWorkCounter::PhaseAggregateOverflow as usize]
                    .fetch_add(1, Ordering::Relaxed);
                continue;
            }
            let entry = phases
                .entry((sequence, phase))
                .or_insert(HostPhaseAggregate {
                    sequence,
                    phase,
                    count: 0,
                    wall_ns: 0,
                    thread_cpu_ns: Some(0),
                    complete: 0,
                    error: 0,
                    early_exit: 0,
                    panic: 0,
                });
            entry.count = entry.count.saturating_add(1);
            entry.wall_ns = entry.wall_ns.saturating_add(wall_ns);
            entry.thread_cpu_ns = entry
                .thread_cpu_ns
                .zip(thread_cpu_ns)
                .and_then(|(total, value)| total.checked_add(value));
            match outcome {
                crate::timing::InvocationOutcome::Complete => {
                    entry.complete = entry.complete.saturating_add(1)
                }
                crate::timing::InvocationOutcome::Error => {
                    entry.error = entry.error.saturating_add(1)
                }
                crate::timing::InvocationOutcome::EarlyExit => {
                    entry.early_exit = entry.early_exit.saturating_add(1)
                }
                crate::timing::InvocationOutcome::Panic => {
                    entry.panic = entry.panic.saturating_add(1)
                }
            }
        }
    });
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HostWorkSnapshot {
    counts: [u64; HOST_WORK_COUNTERS],
}

impl HostWorkSnapshot {
    pub fn get(&self, counter: HostWorkCounter) -> u64 {
        self.counts[counter as usize]
    }

    /// Emit every counter, including zeroes, in the caller's existing query
    /// span. Only a settled observation can establish complete operation work.
    pub fn emit(&self) {
        for counter in HostWorkCounter::ALL {
            tracing::debug!(target: "exomonad_harness::timing",
                phase = "compiler_input_work", counter = ?counter,
                count = self.get(counter), "compiler input work");
        }
    }
}

pub fn record_host_work(counter: HostWorkCounter, amount: u64) {
    HOST_WORK.with(|active| {
        let active = active.borrow();
        for (index, observer) in active.iter().enumerate() {
            // Nested calls can reuse the same observation. Count the producer
            // once there while preserving inclusive outer observations.
            if active[..index]
                .iter()
                .any(|previous| Arc::ptr_eq(previous, observer))
            {
                continue;
            }
            let _ = observer.counts[counter as usize].fetch_update(
                Ordering::Relaxed,
                Ordering::Relaxed,
                |previous| Some(previous.saturating_add(amount)),
            );
        }
    });
}

/// Operation-local producer counts. Observer lookup and atomic updates happen
/// once per batch rather than once per visited row. Drop preserves partial work
/// on errors, cancellation and unwinding; completion is reported by the owning
/// phase, not inferred from these totals. No observer means no allocation.
pub struct HostWorkBatch<const N: usize> {
    observers: Vec<Arc<HostWorkObservation>>,
    counters: [HostWorkCounter; N],
    counts: [u64; N],
}

impl<const N: usize> HostWorkBatch<N> {
    pub fn new(counters: [HostWorkCounter; N]) -> Self {
        let observers = HOST_WORK.with(|active| {
            let active = active.borrow();
            let mut observers = Vec::new();
            for observer in active.iter() {
                if !observers.iter().any(|prior| Arc::ptr_eq(prior, observer)) {
                    observers.push(Arc::clone(observer));
                }
            }
            observers
        });
        Self {
            observers,
            counters,
            counts: [0; N],
        }
    }

    #[inline]
    pub fn add(&mut self, counter: HostWorkCounter, amount: u64) {
        if self.observers.is_empty() {
            return;
        }
        if let Some(index) = self.counters.iter().position(|known| *known == counter) {
            self.counts[index] = self.counts[index].saturating_add(amount);
        } else {
            debug_assert!(false, "counter must belong to its observation batch");
        }
    }
}

impl<const N: usize> Drop for HostWorkBatch<N> {
    fn drop(&mut self) {
        for observer in &self.observers {
            for (counter, amount) in self.counters.iter().zip(self.counts) {
                if amount != 0 {
                    let _ = observer.counts[*counter as usize].fetch_update(
                        Ordering::Relaxed,
                        Ordering::Relaxed,
                        |previous| Some(previous.saturating_add(amount)),
                    );
                }
            }
        }
    }
}

pub(crate) fn checkpoint() -> io::Result<()> {
    tidepool_extract_cmd::compiler_host_checkpoint()
}

/// Wait for an immutable-input owner without losing the compiler stop edge.
/// The callback observes a blocked acquisition; it cannot alter lock policy.
pub(crate) fn lock_with_wait<'a, T>(
    owner: &'a std::sync::Mutex<T>,
    mut waiting: impl FnMut(),
) -> io::Result<std::sync::MutexGuard<'a, T>> {
    loop {
        checkpoint()?;
        match owner.try_lock() {
            Ok(held) => return Ok(held),
            Err(std::sync::TryLockError::WouldBlock) => {
                waiting();
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            Err(std::sync::TryLockError::Poisoned(_)) => panic!("immutable input owner lock"),
        }
    }
}

/// Check cancellation between bounded reads. An individual filesystem call
/// still belongs to the OS and cannot be preempted by this cooperative edge.
pub(crate) fn read_to_end(reader: &mut impl Read, bytes: &mut Vec<u8>) -> io::Result<()> {
    let mut chunk = [0; 64 * 1024];
    loop {
        checkpoint()?;
        let count = match reader.read(&mut chunk) {
            Ok(count) => count,
            // Retry a transient syscall interruption through the scope's next
            // checkpoint; only that owner can turn a stop into a refusal.
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        if count == 0 {
            return checkpoint();
        }
        bytes.extend_from_slice(&chunk[..count]);
    }
}

pub(crate) fn read(path: &std::path::Path) -> io::Result<Vec<u8>> {
    checkpoint()?;
    let mut file = std::fs::File::open(path)?;
    let mut bytes = Vec::new();
    read_to_end(&mut file, &mut bytes)?;
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tidepool_extract_cmd::{
        with_compiler_transaction_cancellable, CompilerTransactionCancellation,
        CompilerTransactionClose,
    };

    #[test]
    fn batches_keep_partial_counts_and_construction_scope_without_double_counting() {
        use HostWorkCounter::ExactSelectionNodeVisit;
        let outer = HostWorkObservation::new();
        let later = HostWorkObservation::new();
        let mut inactive = HostWorkBatch::new([ExactSelectionNodeVisit]);
        assert!(inactive.observers.is_empty());
        inactive.add(ExactSelectionNodeVisit, 100);
        outer.scope(|| {
            let refused: io::Result<()> = outer.scope(|| {
                let mut work = HostWorkBatch::new([ExactSelectionNodeVisit]);
                work.add(ExactSelectionNodeVisit, 2);
                later.scope(|| {
                    work.add(ExactSelectionNodeVisit, 3);
                    drop(work);
                });
                Err(io::Error::from(io::ErrorKind::Interrupted))
            });
            assert_eq!(refused.unwrap_err().kind(), io::ErrorKind::Interrupted);
            assert!(std::panic::catch_unwind(|| {
                let mut work = HostWorkBatch::new([ExactSelectionNodeVisit]);
                work.add(ExactSelectionNodeVisit, 7);
                panic!("partial observed work");
            })
            .is_err());
        });
        assert_eq!(outer.snapshot().get(ExactSelectionNodeVisit), 12);
        assert_eq!(later.snapshot().get(ExactSelectionNodeVisit), 0);
    }

    #[test]
    fn input_work_observation_follows_explicit_thread_scopes_and_unwind() {
        let outer = HostWorkObservation::new();
        let inner = HostWorkObservation::new();
        outer.scope(|| {
            record_host_work(HostWorkCounter::CompileViewCapture, 1);
            outer.scope(|| {
                inner.scope(|| record_host_work(HostWorkCounter::ReachableValueVisit, 3));
            });
        });
        assert_eq!(outer.snapshot().get(HostWorkCounter::CompileViewCapture), 1);
        assert_eq!(
            outer.snapshot().get(HostWorkCounter::ReachableValueVisit),
            3
        );
        assert_eq!(
            inner.snapshot().get(HostWorkCounter::ReachableValueVisit),
            3
        );
        let thread_observer = Arc::clone(&outer);
        std::thread::spawn(move || {
            thread_observer.scope(|| record_host_work(HostWorkCounter::SemanticEncodedByte, 17));
        })
        .join()
        .unwrap();
        let unwound = std::panic::catch_unwind(|| {
            outer.scope(|| {
                record_host_work(HostWorkCounter::ColdBootstrap, 1);
                panic!("cancelled observation");
            });
        });
        assert!(unwound.is_err());
        record_host_work(HostWorkCounter::ColdBootstrap, 100);
        assert_eq!(
            outer.snapshot().get(HostWorkCounter::SemanticEncodedByte),
            17
        );
        assert_eq!(outer.snapshot().get(HostWorkCounter::ColdBootstrap), 1);
        assert_eq!(
            inner.snapshot().get(HostWorkCounter::SemanticEncodedByte),
            0
        );
    }

    #[test]
    fn cancelled_owner_wait_refuses_before_the_holder_releases() {
        let owner = std::sync::Mutex::new(());
        let held = owner.lock().unwrap();
        let cancellation = CompilerTransactionCancellation::new();
        let (waiting, observed) = std::sync::mpsc::channel();
        std::thread::scope(|scope| {
            let waiting_cancellation = cancellation.clone();
            let task = scope.spawn(|| {
                with_compiler_transaction_cancellable(
                    waiting_cancellation,
                    |_| {},
                    || {
                        let mut waiting = Some(waiting);
                        lock_with_wait(&owner, || {
                            if let Some(waiting) = waiting.take() {
                                waiting.send(()).unwrap();
                            }
                        })
                        .map(drop)
                    },
                )
            });
            observed.recv().unwrap();
            cancellation.cancel();
            let refused = task.join().unwrap();
            assert_eq!(
                refused.action.unwrap_err().kind(),
                io::ErrorKind::Interrupted
            );
            assert_eq!(refused.close, CompilerTransactionClose::NotStarted);
        });
        drop(held);
        drop(lock_with_wait(&owner, || {}).unwrap());
    }

    #[test]
    fn transient_read_interruption_recovers_but_cancelled_retry_refuses() {
        struct InterruptedOnce {
            first: bool,
            cancellation: Option<CompilerTransactionCancellation>,
            bytes: io::Cursor<&'static [u8]>,
        }
        impl Read for InterruptedOnce {
            fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
                if self.first {
                    self.first = false;
                    if let Some(cancellation) = &self.cancellation {
                        cancellation.cancel();
                    }
                    return Err(io::Error::from(io::ErrorKind::Interrupted));
                }
                self.bytes.read(bytes)
            }
        }
        let mut reader = InterruptedOnce {
            first: true,
            cancellation: None,
            bytes: io::Cursor::new(b"complete"),
        };
        let mut bytes = Vec::new();
        let recovered = with_compiler_transaction_cancellable(
            CompilerTransactionCancellation::new(),
            |_| {},
            || read_to_end(&mut reader, &mut bytes),
        );
        recovered.action.unwrap();
        assert_eq!(bytes, b"complete");
        assert_eq!(recovered.close, CompilerTransactionClose::NotStarted);
        let cancellation = CompilerTransactionCancellation::new();
        let mut reader = InterruptedOnce {
            first: true,
            cancellation: Some(cancellation.clone()),
            bytes: io::Cursor::new(b"must not read"),
        };
        let mut bytes = Vec::new();
        let refused = with_compiler_transaction_cancellable(
            cancellation,
            |_| {},
            || read_to_end(&mut reader, &mut bytes),
        );
        assert_eq!(
            refused.action.unwrap_err().kind(),
            io::ErrorKind::Interrupted
        );
        assert!(bytes.is_empty());
        assert_eq!(reader.bytes.position(), 0);
        assert_eq!(refused.close, CompilerTransactionClose::NotStarted);
    }

    #[test]
    fn chunked_host_read_interrupts_between_reads_and_fresh_scope_recovers() {
        struct CancelAfterRead {
            cancellation: CompilerTransactionCancellation,
            reads: usize,
        }
        impl Read for CancelAfterRead {
            fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
                self.reads += 1;
                bytes.fill(7);
                self.cancellation.cancel();
                Ok(bytes.len())
            }
        }
        let cancellation = CompilerTransactionCancellation::new();
        let mut reader = CancelAfterRead {
            cancellation: cancellation.clone(),
            reads: 0,
        };
        let mut bytes = Vec::new();
        let outcome = with_compiler_transaction_cancellable(
            cancellation,
            |_| {},
            || read_to_end(&mut reader, &mut bytes),
        );
        assert_eq!(
            outcome.action.unwrap_err().kind(),
            io::ErrorKind::Interrupted
        );
        assert_eq!(reader.reads, 1);
        assert_eq!(bytes.len(), 64 * 1024);
        assert_eq!(outcome.close, CompilerTransactionClose::NotStarted);
        let mut recovered = Vec::new();
        let outcome = with_compiler_transaction_cancellable(
            CompilerTransactionCancellation::new(),
            |_| {},
            || read_to_end(&mut io::Cursor::new(b"complete"), &mut recovered),
        );
        outcome.action.unwrap();
        assert_eq!(recovered, b"complete");
        assert_eq!(outcome.close, CompilerTransactionClose::NotStarted);
    }
}
