use super::*;

#[derive(Clone)]
struct WorkbenchExecutionRecord {
    request: WorkbenchRequest,
    state: WorkbenchExecutionState,
    operation_diagnostics: Vec<WorkbenchOperationDiagnosticRecord>,
    invocation_work: Option<Arc<InvocationWork>>,
    cell_terminal: Option<crate::CellExit>,
    boundary_abort: Option<BoundaryAbortCleanup>,
    display_settlements: Arc<DisplayExecutionSettlement>,
    provider_finalization: Option<Arc<crate::resident_tools::ProviderFinalization>>,
    provider_owner: Option<crate::HostedOperationSettlement>,
}

fn retain_committed_cancellation(
    cancellation: &mut crate::WorkbenchCancellationOutcome,
    receipt: &WorkbenchOperationReceipt,
) {
    match cancellation {
        crate::WorkbenchCancellationOutcome::Cancelled { reply, .. }
        | crate::WorkbenchCancellationOutcome::Expired { reply, .. }
        | crate::WorkbenchCancellationOutcome::PublicationSettled { reply, .. } => {
            crate::resident_tools::retain_committed_generation_operation(reply, receipt)
        }
        _ => {}
    }
}

/// Original publication diagnostics are ordinary evidence. They retain no
/// publication guard, source owner, compiler World, or cleanup authority.
#[derive(Debug)]
pub(crate) struct RetirementDiagnosticEvidence {
    detail: String,
    diagnostic: Option<tidepool_toolchain::failclass::FailureEnvelope>,
    observation: crate::resident_workbench::ActorGenerationPublicationRefusalObservation,
    retirement: Option<Arc<tidepool_bridge_effects::RlRetirementReceipt>>,
}

impl RetirementDiagnosticEvidence {
    pub(crate) fn default_refusal(
        receipt: &Arc<tidepool_bridge_effects::RlRetirementReceipt>,
    ) -> Self {
        Self {
            detail: "generation retirement refused because admitted dependent work remains".into(),
            diagnostic: None,
            observation:
                crate::resident_workbench::ActorGenerationPublicationRefusalObservation::Refused,
            retirement: Some(receipt.clone()),
        }
    }

    pub(crate) fn unobserved_publication(error: &ResidentActorWorkbenchError) -> Self {
        let facts = error.failure_facts();
        Self {
            detail: error.to_string(),
            diagnostic: facts.diagnostic,
            observation:
                crate::resident_workbench::ActorGenerationPublicationRefusalObservation::Failed {
                    cause: facts.publication,
                    execution: facts.execution,
                    requires_recovery: true,
                },
            retirement: None,
        }
    }

    pub(crate) fn nonstart(detail: String) -> Self {
        Self {
            detail,
            diagnostic: None,
            observation:
                crate::resident_workbench::ActorGenerationPublicationRefusalObservation::Refused,
            retirement: None,
        }
    }

    #[cfg(test)]
    pub(crate) fn from_refusal(
        refusal: &crate::resident_workbench::ActorGenerationPublicationRefusal,
    ) -> Self {
        Self::from_outcome(refusal.outcome().as_ref(), refusal.observation())
    }

    #[cfg(test)]
    pub(crate) fn from_settlement(
        settlement: &crate::resident_workbench::ActorGenerationPublicationSettlement,
    ) -> Option<Self> {
        let (outcome, observation) = settlement.diagnostic_outcome()?;
        Some(Self::from_outcome(outcome, observation))
    }

    pub(crate) fn from_outcome(
        outcome: &Result<
            crate::resident_workbench::ActorGenerationCommit,
            ResidentActorWorkbenchError,
        >,
        observation: crate::resident_workbench::ActorGenerationPublicationRefusalObservation,
    ) -> Self {
        let (detail, diagnostic) = match outcome {
            Ok(
                crate::resident_workbench::ActorGenerationCommit::Refused(detail)
                | crate::resident_workbench::ActorGenerationCommit::Unconfirmed(detail),
            ) => (detail.to_string(), detail.failure_diagnostic()),
            Err(error) => (error.to_string(), error.failure_facts().diagnostic),
            Ok(crate::resident_workbench::ActorGenerationCommit::Published { .. }) => {
                unreachable!("successful publication has no failure diagnostic")
            }
        };
        Self {
            detail,
            diagnostic,
            observation,
            retirement: None,
        }
    }
}

#[derive(Clone)]
struct WorkbenchOperationDiagnosticRecord {
    operation: WorkbenchOperationId,
    evidence: Option<Arc<RetirementDiagnosticEvidence>>,
    committed: Option<Arc<WorkbenchOperationReceipt>>,
}

/// Issued at the actual admitted effect boundary. A weak journal reference
/// cannot keep an invocation's resources or its native run alive after loss.
pub(crate) struct WorkbenchOperationDiagnosticOwner {
    journal: std::sync::Weak<Mutex<WorkbenchExecutions>>,
    work: std::sync::Weak<InvocationWork>,
    key: WorkbenchReplayKey,
    operation: WorkbenchOperationId,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum WorkbenchDiagnosticRefusal {
    #[error("operation diagnostic journal differs from its issuing owner")]
    JournalChanged,
    #[error("operation diagnostic replay membership differs from its issuing owner")]
    ReplayChanged,
    #[error("operation diagnostic coordinate differs from its issuing owner")]
    OperationChanged,
    #[error("admitted execution journal is unavailable")]
    ExecutionMissing,
    #[error("operation execution differs from its admitted journal")]
    ExecutionChanged,
    #[error("operation invocation allocation differs from its admitted owner")]
    InvocationChanged,
    #[error("unrecorded operation execution is already terminal")]
    ExecutionTerminal,
    #[error("operation diagnostic owner was already admitted")]
    OperationAlreadyAdmitted,
    #[error("admitted operation diagnostic record is unavailable")]
    OperationMissing,
    #[error("operation diagnostic evidence differs from its issued projection")]
    DifferentEvidence,
    #[error("operation diagnostic retention capacity is unavailable")]
    RetentionCapacityUnavailable,
}

/// Only a completed write by the admitted journal owner constructs this
/// receipt. Observing or rendering a primary failure cannot acknowledge it.
pub(crate) struct RecordedRetirementDiagnostic {
    journal: std::sync::Weak<Mutex<WorkbenchExecutions>>,
    work: std::sync::Weak<InvocationWork>,
    key: WorkbenchReplayKey,
    operation: WorkbenchOperationId,
    evidence: Arc<RetirementDiagnosticEvidence>,
}

/// This observation retains the written diagnostic itself, without the full
/// error Arc that can recursively own a published generation or compiler World.
#[derive(Clone, Debug)]
pub(crate) struct RecordedRetirementDiagnosticObservation {
    operation: WorkbenchOperationId,
    evidence: Arc<RetirementDiagnosticEvidence>,
}

impl RecordedRetirementDiagnosticObservation {
    pub(crate) fn detail(&self) -> &str {
        &self.evidence.detail
    }
}

impl WorkbenchOperationDiagnosticOwner {
    pub(crate) fn operation(&self) -> &WorkbenchOperationId {
        &self.operation
    }

    /// Retain the actual publication owner's operation evidence even if its
    /// continuation terminal arrived first. This does not settle that terminal.
    pub(crate) fn record_committed_operation(
        &self,
        receipt: Arc<WorkbenchOperationReceipt>,
    ) -> Result<(), WorkbenchDiagnosticRefusal> {
        if receipt.id != self.operation {
            return Err(WorkbenchDiagnosticRefusal::OperationChanged);
        }
        let journal = self
            .journal
            .upgrade()
            .ok_or(WorkbenchDiagnosticRefusal::ExecutionMissing)?;
        let mut journal = journal.lock();
        let record = journal
            .0
            .get_mut(&self.key)
            .ok_or(WorkbenchDiagnosticRefusal::ExecutionMissing)?;
        if record.request.execution_id() != Some(&self.operation.execution) {
            return Err(WorkbenchDiagnosticRefusal::ExecutionChanged);
        }
        if !record
            .invocation_work
            .as_ref()
            .is_some_and(|actual| std::ptr::eq(Arc::as_ptr(actual), self.work.as_ptr()))
        {
            return Err(WorkbenchDiagnosticRefusal::InvocationChanged);
        }
        let operation = record
            .operation_diagnostics
            .iter_mut()
            .find(|entry| entry.operation == self.operation)
            .ok_or(WorkbenchDiagnosticRefusal::OperationMissing)?;
        if let Some(existing) = &operation.committed {
            if !Arc::ptr_eq(existing, &receipt) {
                return Err(WorkbenchDiagnosticRefusal::DifferentEvidence);
            }
        } else {
            operation.committed = Some(receipt.clone());
        }
        if let WorkbenchExecutionState::Terminal {
            reply,
            cancellation,
        } = &mut record.state
        {
            crate::resident_tools::retain_committed_generation_operation(reply, &receipt);
            retain_committed_cancellation(cancellation, &receipt);
        }
        Ok(())
    }

    pub(crate) fn record(
        &self,
        evidence: Arc<RetirementDiagnosticEvidence>,
    ) -> Result<RecordedRetirementDiagnostic, WorkbenchDiagnosticRefusal> {
        let journal = self
            .journal
            .upgrade()
            .ok_or(WorkbenchDiagnosticRefusal::ExecutionMissing)?;
        // Rendering and diagnostic projection happened before this lock. The
        // stored Arc contains only immutable diagnostic data.
        let written = {
            let mut journal = journal.lock();
            let record = journal
                .0
                .get_mut(&self.key)
                .ok_or(WorkbenchDiagnosticRefusal::ExecutionMissing)?;
            if record.request.execution_id() != Some(&self.operation.execution) {
                return Err(WorkbenchDiagnosticRefusal::ExecutionChanged);
            }
            if !record
                .invocation_work
                .as_ref()
                .is_some_and(|actual| std::ptr::eq(Arc::as_ptr(actual), self.work.as_ptr()))
            {
                return Err(WorkbenchDiagnosticRefusal::InvocationChanged);
            }
            let terminal = matches!(record.state, WorkbenchExecutionState::Terminal { .. });
            let operation = record
                .operation_diagnostics
                .iter_mut()
                .find(|record| record.operation == self.operation)
                .ok_or(WorkbenchDiagnosticRefusal::OperationMissing)?;
            match &operation.evidence {
                Some(written) if Arc::ptr_eq(written, &evidence) => written.clone(),
                Some(_) => return Err(WorkbenchDiagnosticRefusal::DifferentEvidence),
                None if terminal => return Err(WorkbenchDiagnosticRefusal::ExecutionTerminal),
                None => {
                    operation.evidence = Some(evidence.clone());
                    evidence
                }
            }
        };
        Ok(RecordedRetirementDiagnostic {
            journal: self.journal.clone(),
            work: self.work.clone(),
            key: self.key.clone(),
            operation: self.operation.clone(),
            evidence: written,
        })
    }

    pub(crate) fn acknowledge(
        &self,
        receipt: RecordedRetirementDiagnostic,
    ) -> Result<
        RecordedRetirementDiagnosticObservation,
        (WorkbenchDiagnosticRefusal, RecordedRetirementDiagnostic),
    > {
        let refusal = if !std::sync::Weak::ptr_eq(&self.journal, &receipt.journal) {
            Some(WorkbenchDiagnosticRefusal::JournalChanged)
        } else if !std::sync::Weak::ptr_eq(&self.work, &receipt.work) {
            Some(WorkbenchDiagnosticRefusal::InvocationChanged)
        } else if self.key != receipt.key {
            Some(WorkbenchDiagnosticRefusal::ReplayChanged)
        } else if self.operation.execution != receipt.operation.execution {
            Some(WorkbenchDiagnosticRefusal::ExecutionChanged)
        } else if self.operation != receipt.operation {
            Some(WorkbenchDiagnosticRefusal::OperationChanged)
        } else {
            self.validate_written_receipt(&receipt).err()
        };
        if let Some(refusal) = refusal {
            return Err((refusal, receipt));
        }
        Ok(RecordedRetirementDiagnosticObservation {
            operation: receipt.operation,
            evidence: receipt.evidence,
        })
    }

    fn validate_written_receipt(
        &self,
        receipt: &RecordedRetirementDiagnostic,
    ) -> Result<(), WorkbenchDiagnosticRefusal> {
        let journal = self
            .journal
            .upgrade()
            .ok_or(WorkbenchDiagnosticRefusal::ExecutionMissing)?;
        let journal = journal.lock();
        let record = journal
            .0
            .get(&self.key)
            .ok_or(WorkbenchDiagnosticRefusal::ExecutionMissing)?;
        if record.request.execution_id() != Some(&self.operation.execution) {
            return Err(WorkbenchDiagnosticRefusal::ExecutionChanged);
        }
        if !record
            .invocation_work
            .as_ref()
            .is_some_and(|actual| std::ptr::eq(Arc::as_ptr(actual), self.work.as_ptr()))
        {
            return Err(WorkbenchDiagnosticRefusal::InvocationChanged);
        }
        let operation = record
            .operation_diagnostics
            .iter()
            .find(|record| record.operation == self.operation)
            .ok_or(WorkbenchDiagnosticRefusal::OperationMissing)?;
        if !operation
            .evidence
            .as_ref()
            .is_some_and(|written| Arc::ptr_eq(written, &receipt.evidence))
        {
            return Err(WorkbenchDiagnosticRefusal::DifferentEvidence);
        }
        Ok(())
    }
}

#[derive(Clone, Default)]
pub(super) struct BoundaryAbortCleanup {
    pub checkpoints: Vec<crate::lineage::CheckpointCleanup>,
}

/// Exact admitted journal owner for abort extraction and progressive cleanup.
pub(super) struct BoundaryAbortOwner {
    journal: Arc<Mutex<WorkbenchExecutions>>,
    key: WorkbenchReplayKey,
}

impl BoundaryAbortOwner {
    pub(super) fn collect_cleanup(
        &self,
        collect: impl FnOnce() -> BoundaryAbortCleanup,
    ) -> BoundaryAbortCleanup {
        let retained = self.journal.lock().0[&self.key].boundary_abort.clone();
        // The serial actor owns extraction; release the journal lock before
        // entering the checkpoint registry and retain the obligation before awaiting.
        let cleanup = retained.unwrap_or_else(collect);
        self.retain_cleanup(cleanup.clone());
        cleanup
    }

    pub(super) fn retain_cleanup(&self, cleanup: BoundaryAbortCleanup) {
        self.journal
            .lock()
            .0
            .get_mut(&self.key)
            .expect("admitted abort records remain in the journal")
            .boundary_abort = Some(cleanup);
    }
}

#[derive(Clone)]
enum WorkbenchExecutionState {
    Unconfirmed,
    Terminal {
        reply: crate::KernelWorkbenchReply,
        cancellation: crate::WorkbenchCancellationOutcome,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum WorkbenchReplayKey {
    Hosted(crate::resident_tools::WorkbenchCallKey),
    Execution(WorkbenchExecutionId),
}

impl WorkbenchReplayKey {
    fn new(
        execution: &WorkbenchExecutionId,
        invocation: Option<&crate::resident_tools::WorkbenchCallKey>,
    ) -> Self {
        invocation.map_or_else(
            || Self::Execution(execution.clone()),
            |key| Self::Hosted(key.clone()),
        )
    }
}

#[derive(Default)]
pub(super) struct WorkbenchExecutions(
    std::collections::HashMap<WorkbenchReplayKey, WorkbenchExecutionRecord>,
    // Actor callbacks have no notebook invocation, but use the same retained
    // cleanup owner and journal retirement path as admitted notebook calls.
    Vec<Arc<InvocationWork>>,
);

#[derive(Debug, PartialEq, Eq)]
pub(super) enum WorkbenchReplayFailure {
    DifferentInput,
    Unconfirmed,
}

pub(super) enum WorkbenchBoundaryRecord {
    Unconfirmed,
    Terminal(crate::KernelWorkbenchReply),
}

impl WorkbenchExecutions {
    pub(super) fn admit_operation_diagnostic(
        journal: &Arc<Mutex<Self>>,
        operation: WorkbenchOperationId,
        invocation: Option<&crate::resident_tools::WorkbenchCallKey>,
        work: &Arc<InvocationWork>,
    ) -> Result<WorkbenchOperationDiagnosticOwner, WorkbenchDiagnosticRefusal> {
        let key = WorkbenchReplayKey::new(&operation.execution, invocation);
        {
            let mut ledger = journal.lock();
            let record = ledger
                .0
                .get_mut(&key)
                .ok_or(WorkbenchDiagnosticRefusal::ExecutionMissing)?;
            if record.request.execution_id() != Some(&operation.execution) {
                return Err(WorkbenchDiagnosticRefusal::ExecutionChanged);
            }
            if !record
                .invocation_work
                .as_ref()
                .is_some_and(|actual| Arc::ptr_eq(actual, work))
            {
                return Err(WorkbenchDiagnosticRefusal::InvocationChanged);
            }
            if !matches!(record.state, WorkbenchExecutionState::Unconfirmed) {
                return Err(WorkbenchDiagnosticRefusal::ExecutionTerminal);
            }
            if record
                .operation_diagnostics
                .iter()
                .any(|record| record.operation == operation)
            {
                return Err(WorkbenchDiagnosticRefusal::OperationAlreadyAdmitted);
            }
            record
                .operation_diagnostics
                .try_reserve(1)
                .map_err(|_| WorkbenchDiagnosticRefusal::RetentionCapacityUnavailable)?;
            record
                .operation_diagnostics
                .push(WorkbenchOperationDiagnosticRecord {
                    operation: operation.clone(),
                    evidence: None,
                    committed: None,
                });
        }
        Ok(WorkbenchOperationDiagnosticOwner {
            journal: Arc::downgrade(journal),
            work: Arc::downgrade(work),
            key,
            operation,
        })
    }

    pub(super) fn admit_source_invocation(
        journal: &Arc<Mutex<Self>>,
        actor: ActorRef,
        reservation: RequestReservationOwner,
        source: crate::resident_workbench::generation_admission::SourceDependency,
        request: &WorkbenchRequest,
        invocation: Option<&crate::resident_tools::WorkbenchCallKey>,
        control: Option<&Arc<crate::WorkbenchExecutionControl>>,
    ) -> Result<
        Arc<InvocationWork>,
        crate::resident_workbench::generation_admission::GenerationAdmissionError,
    > {
        source.clone().with_open_admission(|| {
            let work = InvocationWork::new_source(actor, reservation, source);
            let mut journal = journal.lock();
            if let Some(execution) = request.execution_id() {
                journal.begin(execution, request.clone(), invocation);
                journal.bind_provider_finalization(execution, invocation, control);
            }
            journal.retain_invocation_work(work.clone(), request.execution_id(), invocation);
            work
        })
    }

    /// Publish the active record and its selection-pending cleanup owner under
    /// the same journal lock. Retirement must never observe active work without
    /// either its issued source or an explicit unclassified root.
    pub(super) fn begin_selecting_invocation(
        &mut self,
        actor: ActorRef,
        execution: &WorkbenchExecutionId,
        request: &WorkbenchRequest,
        invocation: Option<&crate::resident_tools::WorkbenchCallKey>,
        control: &Arc<crate::WorkbenchExecutionControl>,
    ) -> Arc<InvocationWork> {
        let work = InvocationWork::new_selecting(
            actor,
            control
                .reservation_owner(actor)
                .expect("admitted tool reservation"),
        );
        self.begin(execution, request.clone(), invocation);
        self.bind_provider_finalization(execution, invocation, Some(control));
        self.retain_invocation_work(work.clone(), Some(execution), invocation);
        work
    }

    pub(super) fn generation_observations(
        &self,
        dependency: &crate::resident_workbench::generation_admission::GenerationDependency,
        coordinator: Option<&Arc<InvocationWork>>,
    ) -> Vec<invocation_work::GenerationInvocationObservation> {
        let mut observed = Vec::new();
        for record in self.0.values() {
            let Some(work) = &record.invocation_work else {
                continue;
            };
            let active = matches!(record.state, WorkbenchExecutionState::Unconfirmed)
                && !coordinator.is_some_and(|coordinator| Arc::ptr_eq(work, coordinator));
            // The exact compiled coordinator only exempts its continuation.
            // Its compiler and resource cleanup obligations are still observed.
            observed.extend(work.generation_observations(dependency, active));
            let source_dependent = work
                .source_observation()
                .is_none_or(|origin| origin.is_unclassified() || origin.depends_on(dependency));
            if source_dependent {
                for display in record.display_settlements.retirement_observations() {
                    let state = match display {
                        display_settlement::DisplayRetirementObservation::PendingProducer(id) => {
                            invocation_work::GenerationInvocationState::DisplayPendingProducer(id)
                        }
                        display_settlement::DisplayRetirementObservation::Publication(
                            id,
                            publication,
                        ) => invocation_work::GenerationInvocationState::DisplayPublication(
                            id,
                            publication,
                        ),
                    };
                    observed.push(invocation_work::GenerationInvocationObservation {
                        actor: work.owner(),
                        reservation: work.reservation_owner(),
                        state,
                    });
                }
            }
        }
        for root in &self.1 {
            observed.extend(root.generation_observations(dependency, false));
        }
        observed
    }

    pub(super) fn hosted_operation_references(
        &self,
        after: Option<&crate::status_tool::OperationReferenceCursor>,
        limit: usize,
    ) -> (
        Vec<crate::status_tool::OperationReferenceCursor>,
        usize,
        bool,
    ) {
        use crate::status_tool::{OperationReferenceCursor, OperationReferenceStage};
        let operations: std::collections::BTreeSet<_> = self
            .0
            .iter()
            .filter_map(|(key, record)| match key {
                WorkbenchReplayKey::Hosted(key) if key.is_original_invocation() => key
                    .invocation()
                    .model_operation()
                    .cloned()
                    .map(|operation| OperationReferenceCursor {
                        stage: if record
                            .provider_finalization
                            .as_ref()
                            .is_some_and(|owner| owner.successfully_settled())
                        {
                            OperationReferenceStage::Retained
                        } else {
                            OperationReferenceStage::Unfinalized
                        },
                        operation,
                    }),
                _ => None,
            })
            .collect();
        let total = operations.len();
        let page: Vec<_> = operations
            .into_iter()
            .filter(|entry| after.is_none_or(|after| entry > after))
            .take(limit + 1)
            .collect();
        let more = page.len() > limit;
        (page.into_iter().take(limit).collect(), total, more)
    }
    pub(super) fn invocation_is_terminal(
        &self,
        invocation: &exomonad_tool::ToolInvocationContext,
    ) -> bool {
        self.0
            .get(&WorkbenchReplayKey::Hosted(invocation.clone().into()))
            .is_some_and(|record| {
                matches!(record.state, WorkbenchExecutionState::Terminal { .. })
                    && record
                        .cell_terminal
                        .as_ref()
                        .is_some_and(|exit| exit.cleanup_confirmed)
            })
    }

    pub(super) fn display_receipt_owner(
        &self,
        execution: &WorkbenchExecutionId,
        invocation: Option<&crate::resident_tools::WorkbenchCallKey>,
    ) -> Option<Arc<DisplayExecutionSettlement>> {
        self.0
            .get(&WorkbenchReplayKey::new(execution, invocation))
            .map(|record| record.display_settlements.clone())
    }

    pub(super) fn freeze_display_receipts(
        &self,
        execution: &WorkbenchExecutionId,
        invocation: Option<&crate::resident_tools::WorkbenchCallKey>,
        result: &mut Result<KernelStep<WorkbenchResponse>, KernelInvocationFailure>,
    ) {
        if let Some(owner) = self.display_receipt_owner(execution, invocation) {
            owner.freeze_step(result);
        }
    }

    pub(super) fn display_observations(
        &self,
    ) -> Vec<(
        WorkbenchOperationId,
        tidepool_runtime::session::WorkbenchDisplayPublication,
    )> {
        let mut observed = self
            .0
            .values()
            .flat_map(|record| record.display_settlements.observations())
            .collect::<Vec<_>>();
        observed.sort_by_key(|(id, _)| {
            (
                id.execution.to_string(),
                id.input_unit_index,
                id.effect_ordinal,
            )
        });
        observed
    }
    pub(super) fn admitted_invocation_work(
        &self,
        execution: &WorkbenchExecutionId,
        invocation: Option<&crate::resident_tools::WorkbenchCallKey>,
    ) -> Option<Arc<InvocationWork>> {
        self.0
            .get(&WorkbenchReplayKey::new(execution, invocation))?
            .invocation_work
            .clone()
    }

    pub(super) fn retain_invocation_work(
        &mut self,
        work: Arc<InvocationWork>,
        execution: Option<&WorkbenchExecutionId>,
        invocation: Option<&crate::resident_tools::WorkbenchCallKey>,
    ) {
        let execution = execution.expect("every admitted invocation has an execution identity");
        let record = self
            .0
            .get_mut(&WorkbenchReplayKey::new(execution, invocation))
            .expect("invocation follows its original journal fence");
        assert!(
            record.invocation_work.is_none(),
            "invocation membership is admitted once"
        );
        record.invocation_work = Some(work);
    }

    pub(super) fn cleanup_warnings(&self) -> Vec<String> {
        self.0
            .values()
            .filter_map(|record| {
                let work = record.invocation_work.as_ref()?;
                if !work.is_closed() {
                    return None;
                }
                let uncertainty = match work.cleanup_observation() {
                    Some(cleanup) => cleanup.uncertainty()?,
                    None => {
                        "cleanup has not been observed; cancellation remains unconfirmed".into()
                    }
                };
                Some(format!(
                    "  {}: {uncertainty}",
                    record.request.execution_id()?
                ))
            })
            .collect()
    }

    pub(super) fn invocation_work(&self) -> Vec<Arc<InvocationWork>> {
        self.0
            .values()
            .filter_map(|record| record.invocation_work.clone())
            .chain(self.1.iter().cloned())
            .collect()
    }

    pub(super) fn actor_scope_root(&mut self, actor: ActorRef) -> Arc<InvocationWork> {
        let reservation = RequestReservationOwner::Scope(0);
        if let Some(root) = self.1.iter().find(|root| {
            root.matches(actor, &reservation)
                && matches!(
                    root.source_observation(),
                    Some(crate::termination::ExecutionSourceOrigin::Neutral)
                )
        }) {
            return root.clone();
        }
        let root = InvocationWork::new_neutral(actor, reservation);
        self.1.push(root.clone());
        root
    }

    pub(super) fn admit_callback_root(
        journal: &Arc<Mutex<Self>>,
        actor: ActorRef,
        reservation: RequestReservationOwner,
        source: crate::resident_workbench::generation_admission::SourceDependency,
    ) -> Result<
        Arc<InvocationWork>,
        crate::resident_workbench::generation_admission::GenerationAdmissionError,
    > {
        source
            .clone()
            .with_open_admission(|| journal.lock().callback_root(actor, reservation, source))
    }

    fn callback_root(
        &mut self,
        actor: ActorRef,
        reservation: RequestReservationOwner,
        source: crate::resident_workbench::generation_admission::SourceDependency,
    ) -> Arc<InvocationWork> {
        if let Some(root) = self.find_callback_root(actor, &reservation, &source) {
            return root;
        }
        let root = InvocationWork::new_source(actor, reservation, source);
        self.1.push(root.clone());
        root
    }

    pub(super) fn find_callback_root(
        &self,
        actor: ActorRef,
        reservation: &RequestReservationOwner,
        source: &crate::resident_workbench::generation_admission::SourceDependency,
    ) -> Option<Arc<InvocationWork>> {
        self.1.iter().find(|root| {
            root.matches(actor, reservation)
                && matches!(root.source_observation(), Some(crate::termination::ExecutionSourceOrigin::Actor(selected)) if selected == source)
        }).cloned()
    }

    pub(super) fn lookup(
        &self,
        execution: &WorkbenchExecutionId,
        request: &WorkbenchRequest,
        invocation: Option<&crate::resident_tools::WorkbenchCallKey>,
    ) -> Result<Option<crate::KernelWorkbenchReply>, WorkbenchReplayFailure> {
        let Some(record) = self.0.get(&WorkbenchReplayKey::new(execution, invocation)) else {
            return Ok(None);
        };
        #[allow(
            clippy::expect_used,
            reason = "every record enters this journal through `begin`, whose \
                      only caller stores it precisely when `request.execution_id()` \
                      was already Some; no path inserts a record without one"
        )]
        let comparable = request.clone().with_execution_id(
            record
                .request
                .execution_id()
                .expect("retained execution identity")
                .clone(),
        );
        if record.request != comparable {
            return Err(WorkbenchReplayFailure::DifferentInput);
        }
        match &record.state {
            WorkbenchExecutionState::Unconfirmed => Err(WorkbenchReplayFailure::Unconfirmed),
            WorkbenchExecutionState::Terminal { reply, .. } => Ok(Some(reply.clone())),
        }
    }

    pub(super) fn lookup_for_provider_control(
        &self,
        execution: &WorkbenchExecutionId,
        request: &WorkbenchRequest,
        invocation: Option<&crate::resident_tools::WorkbenchCallKey>,
        control: Option<&Arc<crate::WorkbenchExecutionControl>>,
    ) -> Result<Option<crate::KernelWorkbenchReply>, WorkbenchReplayFailure> {
        let reply = self.lookup(execution, request, invocation)?;
        if reply.is_some() {
            self.adopt_provider_replay(execution, invocation, control);
        }
        Ok(reply)
    }

    pub(super) fn begin(
        &mut self,
        execution: &WorkbenchExecutionId,
        request: WorkbenchRequest,
        invocation: Option<&crate::resident_tools::WorkbenchCallKey>,
    ) {
        self.0.insert(
            WorkbenchReplayKey::new(execution, invocation),
            WorkbenchExecutionRecord {
                request,
                state: WorkbenchExecutionState::Unconfirmed,
                operation_diagnostics: Vec::new(),
                invocation_work: None,
                cell_terminal: None,
                boundary_abort: None,
                display_settlements: Arc::new(DisplayExecutionSettlement::new(execution.clone())),
                provider_finalization: None,
                provider_owner: None,
            },
        );
    }

    pub(super) fn record(
        &mut self,
        execution: WorkbenchExecutionId,
        request: WorkbenchRequest,
        mut reply: crate::KernelWorkbenchReply,
        mut cancellation: crate::WorkbenchCancellationOutcome,
        invocation: Option<&crate::resident_tools::WorkbenchCallKey>,
    ) {
        let key = WorkbenchReplayKey::new(&execution, invocation);
        let invocation_work = self
            .0
            .get(&key)
            .and_then(|record| record.invocation_work.clone());
        let boundary_abort = self
            .0
            .get(&key)
            .and_then(|record| record.boundary_abort.clone());
        let cell_terminal = self
            .0
            .get(&key)
            .and_then(|record| record.cell_terminal.clone());
        let display_settlements = self
            .0
            .get(&key)
            .map(|record| record.display_settlements.clone())
            .unwrap_or_else(|| Arc::new(DisplayExecutionSettlement::new(execution.clone())));
        let provider_owner = self
            .0
            .get(&key)
            .and_then(|record| record.provider_owner.clone());
        let provider_finalization = self
            .0
            .get(&key)
            .and_then(|record| record.provider_finalization.clone());
        let operation_diagnostics = self
            .0
            .get_mut(&key)
            .map(|record| std::mem::take(&mut record.operation_diagnostics))
            .unwrap_or_default();
        for receipt in operation_diagnostics
            .iter()
            .filter_map(|entry| entry.committed.as_ref())
        {
            crate::resident_tools::retain_committed_generation_operation(&mut reply, receipt);
            retain_committed_cancellation(&mut cancellation, receipt);
        }
        self.0.insert(
            key,
            WorkbenchExecutionRecord {
                request,
                operation_diagnostics,
                state: WorkbenchExecutionState::Terminal {
                    reply,
                    cancellation,
                },
                invocation_work,
                cell_terminal,
                boundary_abort,
                display_settlements,
                provider_finalization,
                provider_owner,
            },
        );
    }

    pub(super) fn bind_provider_finalization(
        &mut self,
        execution: &WorkbenchExecutionId,
        invocation: Option<&crate::resident_tools::WorkbenchCallKey>,
        control: Option<&Arc<crate::WorkbenchExecutionControl>>,
    ) {
        let Some(control) = control else {
            return;
        };
        // Generic serial tools have actor-local controls but no provider
        // workbench custody. Their existing completion contract is unchanged.
        let Some(owner) = control
            .provider_owner
            .get()
            .and_then(|owner| owner.upgrade())
        else {
            return;
        };
        control.provider_finalization.admit();
        let record = self
            .0
            .get_mut(&WorkbenchReplayKey::new(execution, invocation))
            .expect("provider finalization follows native admission");
        record.provider_finalization = Some(control.provider_finalization.clone());
        record.provider_owner = Some(owner);
    }

    /// Called only after this journal's exact-input lookup returned a terminal
    /// reply. Physical redispatch shares the original owner, not a new outcome.
    fn adopt_provider_replay(
        &self,
        execution: &WorkbenchExecutionId,
        invocation: Option<&crate::resident_tools::WorkbenchCallKey>,
        control: Option<&Arc<crate::WorkbenchExecutionControl>>,
    ) {
        if let (Some(record), Some(control)) = (
            self.0.get(&WorkbenchReplayKey::new(execution, invocation)),
            control,
        ) {
            if let Some(owner) = &record.provider_owner {
                if control.invocation.as_ref() == Some(owner.key()) {
                    let _ = control.provider_replay.set(owner.clone());
                }
            }
        }
    }

    fn provider_cleanup_record(
        &mut self,
        boundary: &crate::ContextCheckpointBoundary,
    ) -> Result<&mut WorkbenchExecutionRecord, KernelBehaviorError> {
        let keys = self
            .0
            .iter()
            .filter(|(_, record)| record.request.checkpoint_boundary() == Some(boundary))
            .map(|(key, _)| key.clone())
            .collect::<Vec<_>>();
        let exact = match keys.as_slice() {
            [WorkbenchReplayKey::Hosted(invocation)] => invocation.is_original_invocation(),
            [WorkbenchReplayKey::Execution(_)] => boundary.hosted().is_none(),
            _ => false,
        };
        if !exact {
            return Err(KernelBehaviorError::new(
                "provider invocation cleanup lacks one exact original journal owner",
            ));
        }
        Ok(self
            .0
            .get_mut(&keys[0])
            .expect("retained original journal owner"))
    }

    pub(super) fn provider_invocation_work(
        &mut self,
        boundary: &crate::ContextCheckpointBoundary,
    ) -> Result<Option<Arc<InvocationWork>>, KernelBehaviorError> {
        Ok(self
            .provider_cleanup_record(boundary)?
            .invocation_work
            .clone())
    }

    pub(super) fn finalize_provider_boundary(
        &self,
        boundary: &crate::ContextCheckpointBoundary,
        result: Result<crate::ProviderFinalizationKind, String>,
    ) {
        let records = self
            .0
            .iter()
            .filter(|(key, _)| {
                matches!(key,
            WorkbenchReplayKey::Hosted(invocation) if invocation.matches_boundary(boundary))
            })
            .collect::<Vec<_>>();
        let exact = matches!(records.as_slice(), [(WorkbenchReplayKey::Hosted(invocation), _)] if invocation.is_original_invocation());
        for (_, record) in records {
            if let Some(owner) = &record.provider_finalization {
                let cleanup_unconfirmed = record.invocation_work.as_ref().is_some_and(|work| {
                    work.cleanup_observation()
                        .is_none_or(|cleanup| cleanup.uncertainty().is_some())
                });
                owner.finish(if !exact {
                    Err("nested or multiple native cells do not prove the original provider boundary".into())
                } else if result.is_ok() && cleanup_unconfirmed {
                    Err("provider invocation cleanup remains unconfirmed".into())
                } else { result.clone() });
            }
        }
    }

    pub(super) fn pending_provider_boundaries(&self) -> Vec<crate::ContextCheckpointBoundary> {
        let mut boundaries = Vec::new();
        for record in self.0.values().filter(|record| {
            record
                .provider_finalization
                .as_ref()
                .is_some_and(|owner| !owner.successfully_settled())
        }) {
            if let Some(boundary) = record.request.checkpoint_boundary() {
                if !boundaries.contains(boundary) {
                    boundaries.push(boundary.clone());
                }
            }
        }
        boundaries
    }

    pub(super) fn boundary_abort_owner(
        journal: &Arc<Mutex<Self>>,
        boundary: &crate::ContextCheckpointBoundary,
        has_pending_work: impl FnOnce() -> bool,
    ) -> Result<Option<BoundaryAbortOwner>, KernelBehaviorError> {
        let key = boundary
            .hosted()
            .map(|operation| {
                WorkbenchReplayKey::Hosted(crate::resident_tools::WorkbenchCallKey::original(
                    operation,
                ))
            })
            .filter(|key| journal.lock().0.contains_key(key));
        if let Some(key) = key {
            return Ok(Some(BoundaryAbortOwner {
                journal: journal.clone(),
                key,
            }));
        }
        if has_pending_work() {
            return Err(KernelBehaviorError {
                detail: "output abort has no exact admitted invocation owner".into(),
                diagnostic: None,
            });
        }
        Ok(None)
    }

    pub(super) fn retain_cell_terminal(
        &mut self,
        execution: &WorkbenchExecutionId,
        invocation: Option<&crate::resident_tools::WorkbenchCallKey>,
        exit: crate::CellExit,
    ) {
        let record = self
            .0
            .get_mut(&WorkbenchReplayKey::new(execution, invocation))
            .expect("cell terminal follows admitted execution");
        record.cell_terminal = Some(exit);
    }

    pub(super) fn cell_allows_publication(
        &self,
        boundary: &crate::ContextCheckpointBoundary,
    ) -> bool {
        self.0
            .iter()
            .filter(|(key, _)| {
                matches!(key,
            WorkbenchReplayKey::Hosted(invocation) if invocation.matches_boundary(boundary))
            })
            .all(|(_, record)| {
                record
                    .cell_terminal
                    .as_ref()
                    .is_some_and(crate::CellExit::permits_context_commit)
            })
    }

    pub(super) fn cancellation(
        &self,
        execution: WorkbenchExecutionId,
        invocation: Option<&crate::resident_tools::WorkbenchCallKey>,
    ) -> crate::WorkbenchCancellationOutcome {
        match self.0.get(&WorkbenchReplayKey::new(&execution, invocation)) {
            None => crate::WorkbenchCancellationOutcome::UnknownEvaluation { execution },
            Some(record) => match &record.state {
                WorkbenchExecutionState::Unconfirmed =>
                {
                    #[allow(
                        clippy::expect_used,
                        reason = "every record enters this journal through `begin`, whose \
                                  only caller stores it precisely when `request.execution_id()` \
                                  was already Some; no path inserts a record without one"
                    )]
                    crate::WorkbenchCancellationOutcome::Unconfirmed {
                        execution: record
                            .request
                            .execution_id()
                            .expect("retained execution identity")
                            .clone(),
                    }
                }
                WorkbenchExecutionState::Terminal { cancellation, .. } => cancellation.clone(),
            },
        }
    }

    pub(super) fn at_boundary(
        &self,
        boundary: &crate::ContextCheckpointBoundary,
    ) -> Option<WorkbenchBoundaryRecord> {
        let mut terminal = None;
        for (key, record) in &self.0 {
            let WorkbenchReplayKey::Hosted(invocation) = key else {
                continue;
            };
            if !invocation.matches_boundary(boundary) {
                continue;
            }
            // Even one completed nested call does not prove that the enclosing
            // provider program finished or what result it returned.
            if !invocation.is_original_invocation() {
                return Some(WorkbenchBoundaryRecord::Unconfirmed);
            }
            match &record.state {
                WorkbenchExecutionState::Unconfirmed => {
                    return Some(WorkbenchBoundaryRecord::Unconfirmed);
                }
                WorkbenchExecutionState::Terminal { reply, .. } => {
                    // Several local invocations may share an original model call.
                    // None of their individual replies proves its combined result.
                    if terminal.is_some() {
                        return Some(WorkbenchBoundaryRecord::Unconfirmed);
                    }
                    terminal = Some(reply.clone());
                }
            }
        }
        terminal.map(WorkbenchBoundaryRecord::Terminal)
    }

    /// Every retained execution whose outcome is known, paired with the raw
    /// request it replays (cell source included, when it was a cell
    /// submission rather than a hosted tool call) and the reply it produced.
    /// The read side of `begin`/`record`; this is the same journal that
    /// already exists for hosted-call replay dedup, not a second one kept
    /// for status rendering. Feeds `ResidentKernelBehavior::live_status_text`
    /// via `status_rendering::render_bindings_section`.
    pub(super) fn terminal_entries(
        &self,
    ) -> Vec<(
        WorkbenchExecutionId,
        &WorkbenchRequest,
        &crate::KernelWorkbenchReply,
    )> {
        self.0
            .values()
            .filter_map(|record| match &record.state {
                WorkbenchExecutionState::Terminal { reply, .. } => record
                    .request
                    .execution_id()
                    .map(|execution| (execution.clone(), &record.request, reply)),
                WorkbenchExecutionState::Unconfirmed => None,
            })
            .collect()
    }
}

#[cfg(test)]
pub(crate) fn assert_publication_transport_protocol(
    workbench: &crate::resident_workbench::ResidentActorWorkbench<
        frunk::HNil,
        tidepool_mcp::CapturedOutput,
    >,
    state: Arc<crate::resident_workbench::InstalledToolsState>,
    preparations: Vec<crate::resident_workbench::PreparedActorGeneration>,
) -> futures_util::future::BoxFuture<'_, ()> {
    Box::pin(async move {
        let preparation_owner = crate::CompilerPreparationOwner::new();
        let preparations = preparations
            .into_iter()
            .map(|prepared| {
                workbench
                    .generation_publisher(
                        state.clone(),
                        crate::resident_workbench::ActorPublicationOwner::Preparation(
                            preparation_owner.client(),
                        ),
                    )
                    .into_publication_preparation(
                        prepared,
                        tidepool_runtime::session::PublicationDecision::new(),
                        crate::resident_workbench::ActorGenerationPublication::Terminal,
                    )
            })
            .collect::<Vec<_>>();
        assert_eq!(preparations.len(), 3);
        let actor = preparations[0].actor();
        let mut journals = Vec::new();
        let mut works = Vec::new();
        let mut diagnostics = Vec::new();
        for _ in 0..3 {
            let control = crate::WorkbenchExecutionControl::untracked();
            let execution = control.execution_id(actor);
            let request = WorkbenchRequest::from_cell_input("publication protocol observation")
                .with_execution_id(execution.clone());
            let journal = Arc::new(Mutex::new(WorkbenchExecutions::default()));
            let work = journal
                .lock()
                .begin_selecting_invocation(actor, &execution, &request, None, &control);
            let operation = WorkbenchOperationId {
                execution,
                input_unit_index: 0,
                effect_ordinal: 0,
            };
            diagnostics.push(
                WorkbenchExecutions::admit_operation_diagnostic(&journal, operation, None, &work)
                    .unwrap(),
            );
            journals.push(Some(journal));
            works.push(work);
        }
        // This is actual journal loss, not a substituted acknowledgement or a
        // policy flag in the publication attempt. Its owner keeps only Weak.
        drop(journals[1].take());
        let (directory, task) = crate::LocalActorDirectory::start().await.unwrap();
        directory
            .assert_publication_transport_protocol(preparations, state, diagnostics)
            .await;
        {
            let journal = journals[0].as_ref().unwrap().lock();
            let written = journal
                .0
                .values()
                .flat_map(|record| record.operation_diagnostics.iter())
                .filter_map(|operation| operation.evidence.as_ref())
                .collect::<Vec<_>>();
            assert_eq!(written.len(), 1);
            assert!(matches!(
                &written[0].observation,
                crate::resident_workbench::ActorGenerationPublicationRefusalObservation::Refused
            ));
        }
        assert!(journals[2]
            .as_ref()
            .unwrap()
            .lock()
            .0
            .values()
            .all(|record| {
                record
                    .operation_diagnostics
                    .iter()
                    .all(|operation| operation.evidence.is_none())
            }));
        directory.stop_owner_for_test().await;
        tokio::time::timeout(std::time::Duration::from_secs(10), task)
            .await
            .unwrap()
            .unwrap();
        drop(works);
        drop(preparation_owner);
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn committed_operation_evidence_and_failure_terminal_commute_without_reexecution() {
        // This exercises the actual admitted diagnostic/journal owner, not
        // generation publication or a fabricated supersession capability.
        let fixture = invocation_work::tests::Fixture::start().await;
        let actor = fixture.actor.identity();
        for terminal_first in [false, true] {
            let control = crate::WorkbenchExecutionControl::untracked();
            let execution = control.execution_id(actor);
            let request = WorkbenchRequest::from_cell_input("reload operation receipt ordering")
                .with_execution_id(execution.clone());
            let journal = Arc::new(Mutex::new(WorkbenchExecutions::default()));
            let work = journal
                .lock()
                .begin_selecting_invocation(actor, &execution, &request, None, &control);
            let operation = WorkbenchOperationId {
                execution: execution.clone(),
                input_unit_index: 0,
                effect_ordinal: 1,
            };
            let owner = WorkbenchExecutions::admit_operation_diagnostic(
                &journal,
                operation.clone(),
                None,
                &work,
            )
            .unwrap();
            let committed = Arc::new(WorkbenchOperationReceipt {
                id: operation,
                effect: "reloadSource".into(),
                disposition: WorkbenchOperationDisposition::Committed,
                display: None,
                display_publication: None,
            });
            let failure = Err(crate::KernelInvocationFailure::Failed {
                actor,
                detail: "continuation task lost".into(),
                receipts: Vec::new(),
                diagnostic: None,
            });
            let terminal = || {
                journal.lock().record(
                    execution.clone(),
                    request.clone(),
                    failure.clone(),
                    crate::WorkbenchCancellationOutcome::PublicationSettled {
                        execution: execution.clone(),
                        reply: failure.clone(),
                    },
                    None,
                )
            };
            if terminal_first {
                terminal();
            }
            owner.record_committed_operation(committed.clone()).unwrap();
            if !terminal_first {
                terminal();
            }
            owner.record_committed_operation(committed.clone()).unwrap();
            let ledger = journal.lock();
            let reply = ledger.lookup(&execution, &request, None).unwrap().unwrap();
            let failure = reply.unwrap_err();
            assert!(failure.to_string().contains("continuation task lost"));
            assert_eq!(failure.receipts().len(), 1);
            assert_eq!(failure.receipts()[0].status, WorkbenchItemStatus::Stopped);
            assert_eq!(
                failure.receipts()[0].operations,
                [committed.as_ref().clone()]
            );
            assert!(failure.receipts()[0].value.is_none());
            let crate::WorkbenchCancellationOutcome::PublicationSettled { reply, .. } =
                ledger.cancellation(execution.clone(), None)
            else {
                panic!("original cancellation class retained")
            };
            assert_eq!(reply.unwrap_err().receipts(), failure.receipts());
            assert!(Arc::ptr_eq(
                ledger.0.get(&owner.key).unwrap().operation_diagnostics[0]
                    .committed
                    .as_ref()
                    .unwrap(),
                &committed
            ));
            drop(ledger);
            let other_receipt = Arc::new(committed.as_ref().clone());
            assert_eq!(
                owner.record_committed_operation(other_receipt),
                Err(WorkbenchDiagnosticRefusal::DifferentEvidence)
            );
            work.close();
        }
        fixture.finish().await;
    }

    #[tokio::test]
    async fn continuing_commit_with_lost_task_keeps_receipt_but_not_settlement_proof() {
        // Actual journal and publication-decision owners; no generation reset
        // capability is manufactured by this transport-classification control.
        let fixture = invocation_work::tests::Fixture::start().await;
        let actor = fixture.actor.identity();
        let invocation = exomonad_tool::ToolInvocationContext::external(
            "thread".into(),
            "turn".into(),
            "reload".into(),
            None,
            None,
        );
        let control = crate::WorkbenchExecutionControl::from_invocation(Some(invocation));
        let hosted = crate::HostedOperationSettlement::issue(actor, control.clone());
        let execution = control.execution_id(actor);
        let request = WorkbenchRequest::from_cell_input("reload receipt classification")
            .with_execution_id(execution.clone());
        let journal = Arc::new(Mutex::new(WorkbenchExecutions::default()));
        let work = journal
            .lock()
            .begin_selecting_invocation(actor, &execution, &request, None, &control);
        let owner = WorkbenchExecutions::admit_operation_diagnostic(
            &journal,
            WorkbenchOperationId {
                execution: execution.clone(),
                input_unit_index: 0,
                effect_ordinal: 0,
            },
            None,
            &work,
        )
        .unwrap();
        control.arm_sleep();
        let decision = control.publication_decision();
        let claim = decision.claim_commit().unwrap();
        assert!(!control.request_cancellation());
        let pending = claim.published_continuing();
        assert!(pending);
        control.complete_continuing_publication(pending);
        let committed = Arc::new(WorkbenchOperationReceipt {
            id: owner.operation().clone(),
            effect: "reloadSource".into(),
            disposition: WorkbenchOperationDisposition::Committed,
            display: None,
            display_publication: None,
        });
        owner.record_committed_operation(committed.clone()).unwrap();
        control.mark_unconfirmed();
        let failure = Err(crate::KernelInvocationFailure::ActorExited(actor));
        journal.lock().record(
            execution.clone(),
            request.clone(),
            failure,
            crate::WorkbenchCancellationOutcome::Unconfirmed {
                execution: execution.clone(),
            },
            None,
        );
        let reply = journal
            .lock()
            .lookup(&execution, &request, None)
            .unwrap()
            .unwrap();
        assert_eq!(
            reply.as_ref().unwrap_err().receipts()[0].operations,
            [committed.as_ref().clone()]
        );
        control.settle(reply.clone());
        assert!(matches!(
            control.cancellation_outcome(execution, reply.clone()),
            crate::WorkbenchCancellationOutcome::Unconfirmed { .. }
        ));
        assert!(matches!(
            hosted.terminal(),
            crate::HostedOperationTerminal::Settled(
                crate::WorkbenchCancellationOutcome::Unconfirmed { .. }
            )
        ));
        assert_eq!(hosted.reply(), Some(reply));
        work.close();
        fixture.finish().await;
    }

    #[tokio::test]
    async fn retirement_diagnostic_write_survives_lost_receipt_and_continuation_failure() {
        let fixture = invocation_work::tests::Fixture::start().await;
        let actor = fixture.actor.identity();
        let control = crate::WorkbenchExecutionControl::untracked();
        let execution = control.execution_id(actor);
        let request = WorkbenchRequest::from_cell_input("retirement diagnostic journal")
            .with_execution_id(execution.clone());
        let journal = Arc::new(Mutex::new(WorkbenchExecutions::default()));
        let work = journal
            .lock()
            .begin_selecting_invocation(actor, &execution, &request, None, &control);
        let operation = WorkbenchOperationId {
            execution: execution.clone(),
            input_unit_index: 0,
            effect_ordinal: 0,
        };
        let owner = WorkbenchExecutions::admit_operation_diagnostic(
            &journal,
            operation.clone(),
            None,
            &work,
        )
        .unwrap();
        assert!(matches!(
            WorkbenchExecutions::admit_operation_diagnostic(
                &journal,
                operation.clone(),
                None,
                &work
            ),
            Err(WorkbenchDiagnosticRefusal::OperationAlreadyAdmitted)
        ));
        let evidence = Arc::new(RetirementDiagnosticEvidence {
            detail: "original publication refusal".into(),
            diagnostic: None,
            observation:
                crate::resident_workbench::ActorGenerationPublicationRefusalObservation::Refused,
            retirement: None,
        });
        // Losing the receipt does not erase the write or require a new evidence
        // identity. The actual owning phase keeps this same projection Arc.
        drop(owner.record(evidence.clone()).unwrap());
        journal.lock().record(
            execution.clone(),
            request,
            Err(crate::KernelInvocationFailure::Failed {
                actor,
                detail: "later continuation failed".into(),
                receipts: Vec::new(),
                diagnostic: None,
            }),
            crate::WorkbenchCancellationOutcome::NotSleeping { execution },
            None,
        );
        let receipt = owner.record(evidence.clone()).unwrap();
        let observation = match owner.acknowledge(receipt) {
            Ok(observation) => observation,
            Err(_) => panic!("same written owner must acknowledge its receipt"),
        };
        assert_eq!(observation.operation, operation);
        assert!(Arc::ptr_eq(&observation.evidence, &evidence));
        let ledger = journal.lock();
        let record = ledger.0.get(&owner.key).unwrap();
        let written = record.operation_diagnostics[0].evidence.as_ref().unwrap();
        assert!(Arc::ptr_eq(written, &evidence));
        assert_eq!(written.detail, "original publication refusal");
        assert!(
            matches!(&record.state, WorkbenchExecutionState::Terminal { reply: Err(crate::KernelInvocationFailure::Failed { detail, .. }), .. } if detail == "later continuation failed")
        );
        drop(ledger);
        let reconstructed = Arc::new(RetirementDiagnosticEvidence {
            detail: "original publication refusal".into(),
            diagnostic: None,
            observation:
                crate::resident_workbench::ActorGenerationPublicationRefusalObservation::Refused,
            retirement: None,
        });
        assert!(matches!(
            owner.record(reconstructed),
            Err(WorkbenchDiagnosticRefusal::DifferentEvidence)
        ));
        work.close();
        fixture.finish().await;
    }

    #[tokio::test]
    async fn retirement_diagnostic_owner_refuses_wrong_membership_and_missing_journal() {
        let fixture = invocation_work::tests::Fixture::start().await;
        let actor = fixture.actor.identity();
        let control = crate::WorkbenchExecutionControl::untracked();
        let execution = control.execution_id(actor);
        let request = WorkbenchRequest::from_cell_input("retirement diagnostic admission")
            .with_execution_id(execution.clone());
        let journal = Arc::new(Mutex::new(WorkbenchExecutions::default()));
        let work = journal
            .lock()
            .begin_selecting_invocation(actor, &execution, &request, None, &control);
        let sibling = InvocationWork::new_neutral(actor, control.reservation_owner(actor).unwrap());
        let operation = WorkbenchOperationId {
            execution: execution.clone(),
            input_unit_index: 0,
            effect_ordinal: 0,
        };
        assert!(matches!(
            WorkbenchExecutions::admit_operation_diagnostic(
                &journal,
                operation.clone(),
                None,
                &sibling
            ),
            Err(WorkbenchDiagnosticRefusal::InvocationChanged)
        ));
        assert!(journal
            .lock()
            .0
            .values()
            .all(|record| record.operation_diagnostics.is_empty()));
        let owner =
            WorkbenchExecutions::admit_operation_diagnostic(&journal, operation, None, &work)
                .unwrap();
        journal.lock().record(
            execution.clone(),
            request,
            Err(crate::KernelInvocationFailure::Cancelled { actor }),
            crate::WorkbenchCancellationOutcome::NotSleeping { execution },
            None,
        );
        let evidence = Arc::new(RetirementDiagnosticEvidence {
            detail: "unrecorded primary remains owned by the attempt".into(),
            diagnostic: None,
            observation:
                crate::resident_workbench::ActorGenerationPublicationRefusalObservation::Refused,
            retirement: None,
        });
        assert!(matches!(
            owner.record(evidence.clone()),
            Err(WorkbenchDiagnosticRefusal::ExecutionTerminal)
        ));
        assert!(journal.lock().0.values().all(|record| record
            .operation_diagnostics
            .iter()
            .all(|operation| operation.evidence.is_none())));
        drop(journal);
        assert!(matches!(
            owner.record(evidence),
            Err(WorkbenchDiagnosticRefusal::ExecutionMissing)
        ));
        work.close();
        sibling.close();
        fixture.finish().await;
    }

    #[tokio::test]
    async fn stale_retirement_diagnostic_owner_cannot_write_replaced_operation() {
        let fixture = invocation_work::tests::Fixture::start().await;
        let actor = fixture.actor.identity();
        let control = crate::WorkbenchExecutionControl::untracked();
        let execution = control.execution_id(actor);
        let request = WorkbenchRequest::from_cell_input("same replay coordinate")
            .with_execution_id(execution.clone());
        let journal = Arc::new(Mutex::new(WorkbenchExecutions::default()));
        let old_work = journal
            .lock()
            .begin_selecting_invocation(actor, &execution, &request, None, &control);
        let operation = WorkbenchOperationId {
            execution: execution.clone(),
            input_unit_index: 0,
            effect_ordinal: 0,
        };
        let old_owner = WorkbenchExecutions::admit_operation_diagnostic(
            &journal,
            operation.clone(),
            None,
            &old_work,
        )
        .unwrap();
        let evidence = Arc::new(RetirementDiagnosticEvidence {
            detail: "old primary".into(),
            diagnostic: None,
            observation:
                crate::resident_workbench::ActorGenerationPublicationRefusalObservation::Refused,
            retirement: None,
        });
        let old_receipt = old_owner.record(evidence.clone()).unwrap();
        // Model replacement through the existing begin issuer, preserving every
        // coordinate but issuing a distinct actual invocation-work allocation.
        let new_work = journal
            .lock()
            .begin_selecting_invocation(actor, &execution, &request, None, &control);
        assert!(!Arc::ptr_eq(&old_work, &new_work));
        let new_owner =
            WorkbenchExecutions::admit_operation_diagnostic(&journal, operation, None, &new_work)
                .unwrap();
        assert!(matches!(
            old_owner.record(evidence),
            Err(WorkbenchDiagnosticRefusal::InvocationChanged)
        ));
        let (reason, same_receipt) = match new_owner.acknowledge(old_receipt) {
            Err(rejected) => rejected,
            Ok(_) => panic!("a foreign invocation cannot acknowledge the old receipt"),
        };
        assert_eq!(reason, WorkbenchDiagnosticRefusal::InvocationChanged);
        let (reason, same_receipt) = match old_owner.acknowledge(same_receipt) {
            Err(rejected) => rejected,
            Ok(_) => panic!("the replaced actual record cannot acknowledge its stale owner"),
        };
        assert_eq!(reason, WorkbenchDiagnosticRefusal::InvocationChanged);
        assert_eq!(same_receipt.evidence.detail, "old primary");
        assert!(journal.lock().0.values().all(|record| record
            .operation_diagnostics
            .iter()
            .all(|operation| operation.evidence.is_none())));
        old_work.close();
        new_work.close();
        fixture.finish().await;
    }

    #[tokio::test]
    async fn retirement_diagnostic_receipt_refusal_preserves_coordinate_cause_and_same_receipt() {
        let fixture = invocation_work::tests::Fixture::start().await;
        let actor = fixture.actor.identity();
        let control = crate::WorkbenchExecutionControl::untracked();
        let execution = control.execution_id(actor);
        let request = WorkbenchRequest::from_cell_input("two actual diagnostic operations")
            .with_execution_id(execution.clone());
        let journal = Arc::new(Mutex::new(WorkbenchExecutions::default()));
        let work = journal
            .lock()
            .begin_selecting_invocation(actor, &execution, &request, None, &control);
        let first = WorkbenchExecutions::admit_operation_diagnostic(
            &journal,
            WorkbenchOperationId {
                execution: execution.clone(),
                input_unit_index: 0,
                effect_ordinal: 0,
            },
            None,
            &work,
        )
        .unwrap();
        let second = WorkbenchExecutions::admit_operation_diagnostic(
            &journal,
            WorkbenchOperationId {
                execution,
                input_unit_index: 0,
                effect_ordinal: 1,
            },
            None,
            &work,
        )
        .unwrap();
        let evidence = Arc::new(RetirementDiagnosticEvidence {
            detail: "same actual first operation".into(),
            diagnostic: None,
            observation:
                crate::resident_workbench::ActorGenerationPublicationRefusalObservation::Refused,
            retirement: None,
        });
        let receipt = first.record(evidence.clone()).unwrap();
        let (reason, returned) = match second.acknowledge(receipt) {
            Err(rejected) => rejected,
            Ok(_) => panic!("a distinct operation cannot acknowledge the first receipt"),
        };
        assert_eq!(reason, WorkbenchDiagnosticRefusal::OperationChanged);
        assert!(Arc::ptr_eq(&returned.evidence, &evidence));
        let observation = match first.acknowledge(returned) {
            Ok(observation) => observation,
            Err(_) => panic!("the returned same receipt remains valid at its actual owner"),
        };
        assert!(Arc::ptr_eq(&observation.evidence, &evidence));
        work.close();
        fixture.finish().await;
    }

    #[test]
    fn operation_discovery_pages_pending_and_finalized_refs_without_losing_pre_receipt_work() {
        use crate::status_tool::{OperationReferenceCursor, OperationReferenceStage};
        let actor = ActorRef {
            id: crate::ActorId(1),
            incarnation: crate::Incarnation::FIRST,
        };
        let mut journal = WorkbenchExecutions::default();
        let mut expected = std::collections::BTreeSet::new();
        for index in (0..81).rev() {
            let operation = exomonad_tool::OriginalOperation {
                origin: exomonad_tool::ConversationOrigin::Embedded {
                    run: "discovery".into(),
                    actor: "/root".into(),
                    incarnation: "1".into(),
                },
                request_id: format!("request-{index:03}"),
                call_id: "same-call".into(),
            };
            let control = crate::WorkbenchExecutionControl::from_invocation(Some(
                exomonad_tool::ToolInvocationContext::original(operation.clone()),
            ));
            let key = control.invocation.as_ref().unwrap();
            let execution = control.execution_id(actor);
            let request = WorkbenchRequest::from_cell_input("owned discovery entry")
                .with_execution_id(execution.clone());
            journal.begin(&execution, request, Some(key));
            let owner = crate::HostedOperationSettlement::issue(actor, control.clone());
            journal.bind_provider_finalization(&execution, Some(key), Some(&control));
            let finalized = index < 40;
            if finalized {
                // Native finalization may precede any Store output/receipt.
                control
                    .provider_finalization
                    .finish(Ok(crate::ProviderFinalizationKind::Completed));
            } else if index == 80 {
                control
                    .provider_finalization
                    .finish(Err("unconfirmed".into()));
            }
            drop(owner);
            expected.insert(OperationReferenceCursor {
                stage: if finalized {
                    OperationReferenceStage::Retained
                } else {
                    OperationReferenceStage::Unfinalized
                },
                operation,
            });
        }
        let (first, total, more) = journal.hosted_operation_references(None, 32);
        assert_eq!(total, 81);
        assert!(more);
        assert!(
            first
                .iter()
                .all(|entry| entry.stage == OperationReferenceStage::Unfinalized),
            "pending refs precede older successful finalization"
        );
        let mut page = first;
        let mut more = more;
        let mut found = Vec::new();
        loop {
            let rendered =
                crate::status_tool::render_operation_references(page.clone(), total, more);
            let rendered: serde_json::Value = serde_json::from_str(&rendered).unwrap();
            assert_eq!(rendered["source"], "actor_native_journal");
            assert_eq!(rendered["total"], total);
            assert_eq!(rendered["limit"], crate::status_tool::OPERATION_PAGE_LIMIT);
            assert_eq!(rendered["state"], "not_queried");
            assert_eq!(
                rendered["operations"],
                serde_json::to_value(
                    page.iter()
                        .map(|entry| &entry.operation)
                        .collect::<Vec<_>>()
                )
                .unwrap()
            );
            assert!(page.len() <= 32);
            let cursor = if more {
                assert_eq!(page.len(), 32);
                let query = crate::status_tool::parse(serde_json::json!({
                    "view": "operation",
                    "after": rendered["next_after"],
                }))
                .unwrap();
                let cursor = query.after().unwrap().clone();
                assert_eq!(Some(&cursor), page.last());
                Some(cursor)
            } else {
                assert!(rendered["next_after"].is_null());
                None
            };
            found.extend(page);
            let Some(cursor) = cursor else {
                break;
            };
            let (next, observed_total, has_more) =
                journal.hosted_operation_references(Some(&cursor), 32);
            assert_eq!(observed_total, total);
            page = next;
            more = has_more;
        }
        assert_eq!(
            found.len(),
            total,
            "an exclusive cursor visits each row once"
        );
        assert_eq!(
            found.into_iter().collect::<std::collections::BTreeSet<_>>(),
            expected
        );
        assert_eq!(
            journal.0.len(),
            81,
            "reads cannot consume execution evidence"
        );
    }

    use futures_util::future::BoxFuture;
    use serde_json::Value;
    use std::time::Duration;
    struct CleanupProbe {
        context: Arc<std::sync::OnceLock<KernelContext>>,
        fail_cleanup: bool,
    }
    impl CleanupProbe {
        fn workbench<'a>(
            &'a mut self,
            _: &'a KernelContext,
            _: crate::ActorWorkbenchInvocation,
            _: Option<Arc<crate::WorkbenchExecutionControl>>,
        ) -> BoxFuture<
            'a,
            Result<
                KernelStep<tidepool_runtime::session::WorkbenchResponse>,
                KernelInvocationFailure,
            >,
        > {
            panic!("no native workbench admitted")
        }
    }

    impl KernelBehavior for CleanupProbe {
        fn start<'a>(
            &'a mut self,
            context: &'a KernelContext,
        ) -> BoxFuture<'a, Result<KernelStep<()>, KernelBehaviorError>> {
            let _ = self.context.set(context.clone());
            Box::pin(async { Ok(KernelStep::Continue(())) })
        }
        fn cast<'a>(
            &'a mut self,
            _: &'a KernelContext,
            _: ActorRef,
            _: MailboxValue,
        ) -> BoxFuture<'a, Result<KernelStep<()>, KernelBehaviorError>> {
            panic!("no mailbox effects admitted")
        }
        fn call<'a>(
            &'a mut self,
            _: &'a KernelContext,
            _: ActorRef,
            _: crate::CallAncestry,
            _: MailboxValue,
        ) -> BoxFuture<'a, Result<KernelStep<MailboxValue>, KernelBehaviorError>> {
            panic!("no mailbox effects admitted")
        }
        fn tool<'a>(
            &'a mut self,
            _: &'a KernelContext,
            _: exomonad_tool::ToolInvocation,
            _: Option<Arc<dyn crate::HostedCheckpointCapture>>,
        ) -> BoxFuture<'a, Result<KernelStep<Value>, KernelInvocationFailure>> {
            panic!("no native tool admitted")
        }
        fn dispatch_workbench(
            &mut self,
            _context: &KernelContext,
            invocation: crate::ActorWorkbenchInvocation,
            control: Option<Arc<crate::WorkbenchExecutionControl>>,
        ) -> crate::WorkbenchDispatch<Self> {
            crate::WorkbenchDispatch::Sequential {
                invocation,
                control,
                executor: |mut behavior, context, invocation, control| {
                    Box::pin(async move {
                        let result = behavior.workbench(&context, invocation, control).await;
                        (behavior, crate::OwnedActorCompletion::new(move |_| result))
                    })
                },
            }
        }
        fn external_application_failed<'a>(
            &'a mut self,
            _: &'a KernelContext,
            _: crate::ExternalApplicationFailure,
        ) -> BoxFuture<'a, crate::ExternalFailureDisposition> {
            panic!("no external application admitted")
        }
        fn shutdown<'a>(
            &'a mut self,
            _: &'a KernelContext,
            _: &'a ActorTerminal,
        ) -> BoxFuture<'a, Result<(), KernelBehaviorError>> {
            Box::pin(async { Ok(()) })
        }
        fn shutdown_components<'a>(
            &'a mut self,
            _: &'a KernelContext,
            _: &'a ActorTerminal,
            _: tokio::time::Instant,
        ) -> BoxFuture<
            'a,
            (
                crate::CleanupComponentOutcome,
                crate::CleanupComponentOutcome,
            ),
        > {
            let fail = self.fail_cleanup;
            Box::pin(async move {
                (
                    crate::CleanupComponentOutcome::Confirmed,
                    if fail {
                        crate::CleanupComponentOutcome::Unconfirmed(
                            "injected child cleanup failure".into(),
                        )
                    } else {
                        crate::CleanupComponentOutcome::Confirmed
                    },
                )
            })
        }
        fn stopped<'a>(
            &'a mut self,
            _: &'a KernelContext,
            _: &'a ActorTerminal,
        ) -> BoxFuture<'a, ()> {
            Box::pin(async {})
        }
        fn child_exited(&mut self, _: crate::ChildExitNotice) {}
    }

    struct ProviderCleanupFixture {
        native: super::super::invocation_work::tests::Fixture,
        behavior: ResidentKernelBehavior<frunk::HNil, tidepool_mcp::CapturedOutput>,
        control: Arc<crate::WorkbenchExecutionControl>,
        execution: WorkbenchExecutionId,
        boundary: crate::ContextCheckpointBoundary,
        request: WorkbenchRequest,
        work: Arc<InvocationWork>,
    }

    impl ProviderCleanupFixture {
        async fn start() -> Self {
            let fixture = super::super::invocation_work::tests::Fixture::start().await;
            let actor = fixture.actor.identity();
            let descriptor = ActorDescriptor::new(
                "provider cleanup fixture",
                crate::ActorPlacement {
                    session: tidepool_repr::SessionId(1),
                    resource_scope: RealmId::fresh(),
                    lexical_scope: tidepool_codegen::scope::ScopeId::ROOT,
                },
            );
            let behavior = ResidentKernelBehavior::with_boot(
                descriptor,
                fixture.environment.clone(),
                ResidentBoot::Workbench,
                Vec::new(),
            );
            let invocation = exomonad_tool::ToolInvocationContext::external(
                "thread".into(),
                "turn".into(),
                "call".into(),
                Some("call".into()),
                None,
            );
            let control = crate::WorkbenchExecutionControl::from_invocation(Some(invocation));
            let key = control.invocation.as_ref().unwrap();
            let execution = control.execution_id(actor);
            let boundary = crate::ContextCheckpointBoundary::external(
                "thread".into(),
                "turn".into(),
                "call".into(),
            );
            let request = WorkbenchRequest::from_cell_input("current operation")
                .with_execution_id(execution.clone())
                .with_checkpoint_boundary(boundary.clone());
            let publications = fixture.actor.hosted_cell();
            publications.publish_provider_transport(actor, control.clone());
            publications.accept(&control);
            let work =
                InvocationWork::new_neutral(actor, control.reservation_owner(actor).unwrap());
            {
                let mut journal = behavior.workbench_executions.lock();
                journal.begin(&execution, request.clone(), Some(key));
                journal.bind_provider_finalization(&execution, Some(key), Some(&control));
                journal.retain_invocation_work(work.clone(), Some(&execution), Some(key));
            }
            Self {
                native: fixture,
                behavior,
                control,
                execution,
                boundary,
                request,
                work,
            }
        }

        fn seal_cell(&self, clean_cell: bool) {
            let reply = WorkbenchResponse {
                status: WorkbenchRunStatus::Completed,
                summary: None,
                items: Vec::new(),
                next_index: 0,
                total: 0,
                publication: None,
            };
            let exit = self.control.finish_cell(
                self.execution.clone(),
                &Ok(KernelStep::Continue(reply.clone())),
                clean_cell,
            );
            self.control.settle(Ok(reply.clone()));
            self.native.actor.hosted_cell().complete(&self.control);
            let mut journal = self.behavior.workbench_executions.lock();
            journal.record(
                self.execution.clone(),
                self.request.clone(),
                Ok(reply.clone()),
                self.control
                    .cancellation_outcome(self.execution.clone(), Ok(reply)),
                self.control.invocation.as_ref(),
            );
            journal.retain_cell_terminal(&self.execution, self.control.invocation.as_ref(), exit);
        }
    }

    #[tokio::test]
    async fn invocation_worker_cleanup_controls_original_provider_acknowledgement() {
        // Separate cell eligibility from worker cleanup. In particular, a
        // sealed successful cell cannot excuse failed resource cleanup.
        for (clean_cell, fail_cleanup) in [(true, false), (true, true), (false, true)] {
            let mut fixture = ProviderCleanupFixture::start().await;
            let work = fixture.work.clone();
            let boundary = fixture.boundary.clone();
            let publications = fixture.native.actor.hosted_cell().clone();
            // Admit both workers through the same startup owner used by Green
            // and scoped actor calls, including a nested invocation scope.
            let scope = work.new_scope().unwrap();
            let mut children = Vec::new();
            for failed in [false, fail_cleanup] {
                let child = fixture
                    .native
                    .kernel
                    .spawn_worker_scoped(
                        None,
                        CleanupProbe {
                            context: Arc::default(),
                            fail_cleanup: failed,
                        },
                        crate::WorkerLifetime::InvocationOwned,
                        scope.clone(),
                    )
                    .await
                    .unwrap();
                assert!(scope.owns_worker(child.identity()));
                children.push(child);
            }
            fixture.seal_cell(clean_cell);
            assert_eq!(
                fixture
                    .behavior
                    .workbench_executions
                    .lock()
                    .cell_allows_publication(&boundary),
                clean_cell
            );
            let owner = publications.retained_boundary(&boundary).unwrap();
            assert!(matches!(
                owner.finalization(),
                crate::HostedOperationFinalization::Pending
            ));
            assert!(work.cleanup_observation().is_none());
            // Invoke the actual production consumer. An unclean cell takes
            // its abort path, which still must clean the retained scope tree.
            let result = tokio::time::timeout(
                Duration::from_secs(1),
                fixture
                    .behavior
                    .tool_completed(&fixture.native.kernel, boundary.clone()),
            )
            .await
            .unwrap();
            assert!(children[0].terminal().cleanup().unwrap().is_confirmed());
            assert_eq!(
                children[1].terminal().cleanup().unwrap().is_confirmed(),
                !fail_cleanup
            );
            assert_eq!(
                work.cleanup_observation().unwrap().uncertainty().is_some(),
                fail_cleanup
            );
            if fail_cleanup {
                let error = result.unwrap_err().to_string();
                assert!(error.contains("injected child cleanup failure"), "{error}");
                assert!(matches!(
                    owner.finalization(),
                    crate::HostedOperationFinalization::Settled(Err(_))
                ));
                assert!(owner.acknowledge().await.is_err());
                assert!(
                    owner.control().is_some(),
                    "uncertainty retains native custody"
                );
                assert_eq!(
                    fixture
                        .behavior
                        .workbench_executions
                        .lock()
                        .pending_provider_boundaries(),
                    vec![boundary.clone()]
                );
                assert!(fixture
                    .native
                    .kernel
                    .forget_terminal_actor(children[1].identity())
                    .await
                    .expect("terminal forget acknowledgement"));
                assert!(fixture
                    .native
                    .kernel
                    .resolve(children[1].identity())
                    .await
                    .expect("directory actor observation")
                    .is_none());
                // The scope's retained LocalActorRef, not a fresh directory
                // lookup, carries the same failed cleanup across retries.
                assert!(fixture
                    .behavior
                    .tool_aborted(&fixture.native.kernel, boundary.clone())
                    .await
                    .is_err());
                assert!(owner.acknowledge().await.is_err());
                assert!(scope.owns_worker(children[1].identity()));
                // An erroneous success caller also cannot overwrite the
                // finalizer's first retained cleanup refusal.
                fixture
                    .behavior
                    .workbench_executions
                    .lock()
                    .finalize_provider_boundary(
                        &boundary,
                        Ok(crate::ProviderFinalizationKind::Completed),
                    );
                assert!(matches!(
                    owner.finalization(),
                    crate::HostedOperationFinalization::Settled(Err(_))
                ));
            } else {
                result.unwrap();
                assert_eq!(
                    owner.acknowledge().await.unwrap(),
                    crate::ProviderFinalizationKind::Completed
                );
                assert_eq!(
                    owner.acknowledge().await.unwrap(),
                    crate::ProviderFinalizationKind::Completed
                );
                assert!(owner.control().is_none());
                assert!(fixture
                    .behavior
                    .workbench_executions
                    .lock()
                    .pending_provider_boundaries()
                    .is_empty());
            }
            let other = crate::ContextCheckpointBoundary::external(
                "thread".into(),
                "turn".into(),
                "other".into(),
            );
            assert!(fixture
                .behavior
                .settle_provider_resources(&fixture.native.kernel, &other)
                .await
                .is_err());
            fixture.native.finish().await;
        }
    }

    #[tokio::test]
    async fn provider_finalizer_refuses_unobserved_or_uncertain_invocation_cleanup() {
        for observe_cleanup in [false, true] {
            let fixture = ProviderCleanupFixture::start().await;
            let child = fixture
                .native
                .kernel
                .spawn_worker_scoped(
                    None,
                    CleanupProbe {
                        context: Arc::default(),
                        fail_cleanup: true,
                    },
                    crate::WorkerLifetime::InvocationOwned,
                    fixture.work.clone(),
                )
                .await
                .unwrap();
            if observe_cleanup {
                let cleanup = fixture
                    .work
                    .cleanup(&fixture.native.environment, &fixture.native.kernel)
                    .await;
                assert!(cleanup.uncertainty().is_some());
                assert!(!child.terminal().cleanup().unwrap().is_confirmed());
            } else {
                assert!(fixture.work.cleanup_observation().is_none());
                assert!(child.terminal().cleanup().is_none());
            }
            fixture.seal_cell(true);
            let owner = fixture
                .native
                .actor
                .hosted_cell()
                .retained_boundary(&fixture.boundary)
                .unwrap();
            assert!(matches!(
                owner.finalization(),
                crate::HostedOperationFinalization::Pending
            ));
            // This owner has never been finalized: its refusal discriminates
            // the invocation-observation guard from first-result retention.
            fixture
                .behavior
                .workbench_executions
                .lock()
                .finalize_provider_boundary(
                    &fixture.boundary,
                    Ok(crate::ProviderFinalizationKind::Completed),
                );
            assert_eq!(
                owner.finalization(),
                crate::HostedOperationFinalization::Settled(Err(
                    "provider invocation cleanup remains unconfirmed".into()
                ))
            );
            assert!(owner.acknowledge().await.is_err());
            assert!(owner.control().is_some());
            let cleanup = fixture
                .work
                .cleanup(&fixture.native.environment, &fixture.native.kernel)
                .await;
            assert!(cleanup.uncertainty().is_some());
            fixture.native.finish().await;
        }
    }

    #[test]
    fn generic_tool_control_does_not_acquire_workbench_provider_custody() {
        let actor = crate::ActorRef::first(crate::ActorId(7));
        let invocation = exomonad_tool::ToolInvocationContext::external(
            "thread".into(),
            "turn".into(),
            "generic".into(),
            None,
            None,
        );
        let control = crate::WorkbenchExecutionControl::from_invocation(Some(invocation));
        let key = control.invocation.as_ref().unwrap();
        let execution = control.execution_id(actor);
        let request = WorkbenchRequest::from_cell_input("genericHandler")
            .with_execution_id(execution.clone());
        let slot = crate::kernel::HostedCellPublications::default();
        slot.claim(&control);
        let mut journal = WorkbenchExecutions::default();
        journal.begin(&execution, request, Some(key));
        journal.bind_provider_finalization(&execution, Some(key), Some(&control));
        assert!(journal.pending_provider_boundaries().is_empty());
        assert!(control.provider_owner.get().is_none());
        slot.complete(&control);
        assert!(slot.retained_operation(key).unwrap().is_none());
        assert!(slot.find(|_| true).is_none());
    }

    #[tokio::test]
    async fn exact_native_replay_shares_provider_settlement_after_retirement() {
        use crate::{
            HostedOperationFinalization, HostedOperationTerminal, ProviderFinalizationKind,
        };
        let actor = crate::ActorRef::first(crate::ActorId(7));
        let invocation = exomonad_tool::ToolInvocationContext::external(
            "thread".into(),
            "turn".into(),
            "call".into(),
            Some("call".into()),
            None,
        );
        let control = crate::WorkbenchExecutionControl::from_invocation(Some(invocation.clone()));
        let key = control.invocation.as_ref().unwrap();
        let execution = control.execution_id(actor);
        let boundary = crate::ContextCheckpointBoundary::external(
            "thread".into(),
            "turn".into(),
            "call".into(),
        );
        let request = WorkbenchRequest::from_cell_input("respond value")
            .with_execution_id(execution.clone())
            .with_checkpoint_boundary(boundary.clone());
        let slot = crate::kernel::HostedCellPublications::default();
        slot.publish_provider_transport(actor, control.clone());
        slot.accept(&control);
        let mut journal = WorkbenchExecutions::default();
        journal.begin(&execution, request.clone(), Some(key));
        journal.bind_provider_finalization(&execution, Some(key), Some(&control));
        let pending_retry =
            crate::WorkbenchExecutionControl::from_invocation(Some(invocation.clone()));
        slot.publish_provider_transport(actor, pending_retry.clone());
        slot.accept(&pending_retry);
        assert_eq!(
            journal.lookup_for_provider_control(
                &execution,
                &request,
                Some(key),
                Some(&pending_retry)
            ),
            Err(WorkbenchReplayFailure::Unconfirmed)
        );
        pending_retry.settle_not_admitted(Err(KernelInvocationFailure::Rejected {
            actor,
            receipts: Vec::new(),
            detail: "original pending".into(),
            diagnostic: None,
        }));
        slot.complete(&pending_retry);
        let pending_original = slot.retained_boundary(&boundary).unwrap();
        assert!(matches!(
            pending_original.terminal(),
            HostedOperationTerminal::Pending
        ));
        assert!(matches!(
            pending_original.finalization(),
            HostedOperationFinalization::Pending
        ));
        let reply = Ok(WorkbenchResponse {
            status: WorkbenchRunStatus::Completed,
            summary: None,
            items: Vec::new(),
            next_index: 0,
            total: 0,
            publication: None,
        });
        control.request_cancellation();
        control.finish_cell(
            execution.clone(),
            &Ok(KernelStep::Continue(reply.clone().unwrap())),
            true,
        );
        control.settle(reply.clone());
        slot.complete(&control);
        let cancellation = control.cancellation_outcome(execution.clone(), reply.clone());
        journal.record(
            execution.clone(),
            request.clone(),
            reply.clone(),
            cancellation,
            Some(key),
        );
        journal
            .finalize_provider_boundary(&boundary, Ok(ProviderFinalizationKind::RetirementAborted));
        let original = slot.retained_boundary(&boundary).unwrap();
        assert!(matches!(
            original.terminal(),
            HostedOperationTerminal::Settled(crate::WorkbenchCancellationOutcome::Cancelled { .. })
        ));
        assert_eq!(
            original.finalization(),
            HostedOperationFinalization::Settled(Ok(ProviderFinalizationKind::RetirementAborted))
        );

        let retry = crate::WorkbenchExecutionControl::from_invocation(Some(invocation.clone()));
        slot.publish_provider_transport(actor, retry.clone());
        slot.accept(&retry);
        assert!(slot
            .retained_operation(key)
            .unwrap()
            .unwrap()
            .same_owner(&original));
        let wrong = WorkbenchRequest::from_cell_input("different effects")
            .with_execution_id(execution.clone())
            .with_checkpoint_boundary(boundary.clone());
        assert_eq!(
            journal.lookup_for_provider_control(&execution, &wrong, Some(key), Some(&retry)),
            Err(WorkbenchReplayFailure::DifferentInput)
        );
        assert!(retry.provider_replay.get().is_none());
        retry.settle_not_admitted(Err(KernelInvocationFailure::Rejected {
            actor,
            receipts: Vec::new(),
            detail: "different input".into(),
            diagnostic: None,
        }));
        slot.complete(&retry);
        assert!(
            slot.retained_boundary(&boundary)
                .unwrap()
                .same_owner(&original),
            "fully rejected physical attempt cannot poison original settlement"
        );
        assert!(matches!(
            original.finalization(),
            HostedOperationFinalization::Settled(Ok(ProviderFinalizationKind::RetirementAborted))
        ));
        let retry = crate::WorkbenchExecutionControl::from_invocation(Some(invocation.clone()));
        slot.publish_provider_transport(actor, retry.clone());
        slot.accept(&retry);
        assert_eq!(
            journal.lookup_for_provider_control(&execution, &request, Some(key), Some(&retry)),
            Ok(Some(reply.clone()))
        );
        retry.settle(reply.clone());
        slot.complete(&retry);
        let recovered = slot.retained_boundary(&boundary).unwrap();
        assert!(original.same_owner(&recovered));
        assert!(
            slot.find(|_| true).is_none(),
            "finished provider custody is not native work"
        );
        assert_eq!(
            recovered.acknowledge().await.unwrap(),
            ProviderFinalizationKind::RetirementAborted
        );
        assert_eq!(
            original.acknowledge().await.unwrap(),
            ProviderFinalizationKind::RetirementAborted
        );
        assert!(
            original.control().is_none(),
            "ack releases large native custody"
        );
        assert!(matches!(
            recovered.terminal(),
            HostedOperationTerminal::Settled(crate::WorkbenchCancellationOutcome::Cancelled { .. })
        ));
        // A fresh physical delivery after ack still resolves through the same
        // exact journal and immutable compact evidence, never a new admission.
        let late = crate::WorkbenchExecutionControl::from_invocation(Some(invocation));
        slot.publish_provider_transport(actor, late.clone());
        slot.accept(&late);
        assert_eq!(
            journal.lookup_for_provider_control(&execution, &request, Some(key), Some(&late)),
            Ok(Some(reply.clone()))
        );
        late.settle(reply);
        slot.complete(&late);
        assert!(slot
            .retained_boundary(&boundary)
            .unwrap()
            .same_owner(&original));
        assert_eq!(
            slot.retained_boundary(&boundary)
                .unwrap()
                .acknowledge()
                .await
                .unwrap(),
            ProviderFinalizationKind::RetirementAborted
        );
    }

    #[test]
    fn abort_owner_refuses_nested_and_foreign_operations_before_checkpoint_extraction() {
        use crate::ContextCheckpointBoundary;
        use tidepool_codegen::scope::ScopeId;
        use tidepool_repr::SessionId;

        let journal = Arc::new(Mutex::new(WorkbenchExecutions::default()));
        let checkpoints = crate::ActorAdmissionRegistry::new();
        let actor = crate::ActorRef::first(crate::ActorId(1));
        let boundary =
            ContextCheckpointBoundary::external("thread".into(), "turn".into(), "call".into());
        assert!(
            WorkbenchExecutions::boundary_abort_owner(&journal, &boundary, || false)
                .unwrap()
                .is_none()
        );
        let mut runtime = crate::lineage::test_support::RuntimeCheckpointFixture::new(SessionId(7));
        let captured = runtime
            .session
            .capture_checkpoint_scope(ScopeId::ROOT)
            .unwrap();
        let captured_scope = captured.captured_scope();
        let token = checkpoints
            .capture_checkpoint(crate::CheckpointCapture {
                metadata: crate::CheckpointCaptureMetadata {
                    session: runtime.id,
                    name: "research".into(),
                    issuer: actor,
                    issuer_capabilities: crate::ActorCapabilities::default(),
                    issuer_model: None,
                    issuer_reasoning: None,
                    issuer_source_layer: crate::CheckpointSourceLayer::default(),
                    boundary: boundary.clone(),
                    issuer_persistence_policy: crate::ActorPersistencePolicy::Ephemeral,
                },
                host_attachment: None,
                captured,
            })
            .expect("fixture checkpoint issuer is open");
        for (index, (thread, request, local, original, namespace)) in [
            ("thread", "turn", "call", "call", Some("haskell")),
            ("thread", "turn", "inner", "call", None),
            ("other-thread", "turn", "call", "call", None),
            ("thread", "other-turn", "call", "call", None),
            ("thread", "turn", "other-call", "other-call", None),
        ]
        .into_iter()
        .enumerate()
        {
            let invocation = crate::resident_tools::WorkbenchCallKey::from(
                exomonad_tool::ToolInvocationContext::external(
                    thread.into(),
                    request.into(),
                    local.into(),
                    Some(original.into()),
                    namespace.map(str::to_owned),
                ),
            );
            let execution = WorkbenchExecutionId::from_digest([index as u8; 16]);
            journal.lock().begin(
                &execution,
                WorkbenchRequest::from_cell_input("pure ()").with_execution_id(execution.clone()),
                Some(&invocation),
            );
            let error = WorkbenchExecutions::boundary_abort_owner(&journal, &boundary, || {
                assert!(
                    journal.try_lock().is_some(),
                    "pending-work observation must run outside the journal lock"
                );
                true
            })
            .err()
            .expect("pending custody needs its exact original owner");
            assert_eq!(
                error.detail,
                "output abort has no exact admitted invocation owner"
            );
            assert_eq!(
                checkpoints.checkpoint(&token, SessionId(7)).unwrap().scope,
                captured_scope
            );
        }
    }

    #[test]
    fn abort_cleanup_survives_retry_without_reextracting_obligations() {
        use crate::ContextCheckpointBoundary;
        use tidepool_codegen::scope::ScopeId;
        use tidepool_repr::SessionId;

        let journal = Arc::new(Mutex::new(WorkbenchExecutions::default()));
        let invocation = crate::resident_tools::WorkbenchCallKey::from(
            exomonad_tool::ToolInvocationContext::external(
                "thread".into(),
                "turn".into(),
                "call".into(),
                Some("call".into()),
                None,
            ),
        );
        let execution = WorkbenchExecutionId::from_digest([9; 16]);
        journal.lock().begin(
            &execution,
            WorkbenchRequest::from_cell_input("pure ()").with_execution_id(execution.clone()),
            Some(&invocation),
        );
        let actor = crate::ActorRef::first(crate::ActorId(1));
        let checkpoints = crate::ActorAdmissionRegistry::new();
        let boundary =
            ContextCheckpointBoundary::external("thread".into(), "turn".into(), "call".into());
        let mut runtime = crate::lineage::test_support::RuntimeCheckpointFixture::new(SessionId(7));
        let captured = runtime
            .session
            .capture_checkpoint_scope(ScopeId::ROOT)
            .unwrap();
        let captured_scope = captured.captured_scope();
        let token = checkpoints
            .capture_checkpoint(crate::CheckpointCapture {
                metadata: crate::CheckpointCaptureMetadata {
                    session: runtime.id,
                    name: "research".into(),
                    issuer: actor,
                    issuer_capabilities: crate::ActorCapabilities::default(),
                    issuer_model: None,
                    issuer_reasoning: None,
                    issuer_source_layer: crate::CheckpointSourceLayer::default(),
                    boundary: boundary.clone(),
                    issuer_persistence_policy: crate::ActorPersistencePolicy::Ephemeral,
                },
                host_attachment: None,
                captured,
            })
            .expect("fixture checkpoint issuer is open");
        let owner = WorkbenchExecutions::boundary_abort_owner(&journal, &boundary, || true)
            .unwrap()
            .unwrap();
        let cleanup = owner.collect_cleanup(|| {
            assert!(
                journal.try_lock().is_some(),
                "checkpoint extraction must run unlocked"
            );
            BoundaryAbortCleanup {
                checkpoints: checkpoints.settle_checkpoints(actor, &boundary, false),
            }
        });
        assert_eq!(cleanup.checkpoints.len(), 1);
        assert_eq!(cleanup.checkpoints[0].scope(), captured_scope);
        assert!(matches!(
            checkpoints.checkpoint(&token, SessionId(7)),
            Err(crate::CheckpointRefusal::CaptureFailed)
        ));
        drop(owner);
        // A failed retirement leaves the exact obligation in the admitted journal.
        let retry = WorkbenchExecutions::boundary_abort_owner(&journal, &boundary, || true)
            .unwrap()
            .unwrap();
        let mut cleanup = retry.collect_cleanup(|| panic!("retry must not detach custody again"));
        assert_eq!(cleanup.checkpoints.len(), 1);
        assert_eq!(cleanup.checkpoints[0].scope(), captured_scope);
        cleanup.checkpoints[0]
            .retire_in(&mut runtime.session)
            .unwrap();
        cleanup.checkpoints.clear();
        retry.retain_cleanup(cleanup);
        let completed = retry.collect_cleanup(|| panic!("completed abort remains idempotent"));
        assert!(completed.checkpoints.is_empty());
    }

    #[test]
    fn recovered_workbench_fences_unsettled_native_calls_and_conflicting_input() {
        let invocation = crate::resident_tools::WorkbenchCallKey::from(
            exomonad_tool::ToolInvocationContext::external(
                "thread".into(),
                "turn".into(),
                "call".into(),
                Some("outer".into()),
                None,
            ),
        );
        let original = WorkbenchExecutionId::from_digest([1; 16]);
        let successor = WorkbenchExecutionId::from_digest([2; 16]);
        let request = WorkbenchRequest::from_cell_input("effectfulAction")
            .with_execution_id(original.clone());
        let mut journal = WorkbenchExecutions::default();
        journal.begin(&original, request.clone(), Some(&invocation));
        let retry = request.with_execution_id(successor.clone());
        assert_eq!(
            journal.lookup(&successor, &retry, Some(&invocation)),
            Err(super::WorkbenchReplayFailure::Unconfirmed)
        );
        let changed = WorkbenchRequest::from_cell_input("differentAction")
            .with_execution_id(successor.clone());
        assert_eq!(
            journal.lookup(&successor, &changed, Some(&invocation)),
            Err(super::WorkbenchReplayFailure::DifferentInput)
        );
        assert!(matches!(journal.cancellation(successor, Some(&invocation)),
            crate::WorkbenchCancellationOutcome::Unconfirmed { execution } if execution == original));
    }

    #[test]
    fn actor_owned_workbench_retry_returns_only_the_exact_committed_call() {
        let execution = WorkbenchExecutionId::from_digest([7; 16]);
        let request = WorkbenchRequest::from_cell_input("effectfulAction")
            .with_execution_id(execution.clone());
        let reply = Ok(WorkbenchResponse {
            status: WorkbenchRunStatus::Committed,
            summary: None,
            items: Vec::new(),
            next_index: 1,
            total: 1,
            publication: None,
        });
        let mut completed = WorkbenchExecutions::default();
        let cancellation = crate::WorkbenchCancellationOutcome::Expired {
            execution: execution.clone(),
            reply: reply.clone(),
        };
        completed.record(
            execution.clone(),
            request.clone(),
            reply.clone(),
            cancellation,
            None,
        );

        assert_eq!(
            completed.lookup(&execution, &request, None),
            Ok(Some(reply))
        );
        assert!(matches!(
            completed.cancellation(execution.clone(), None),
            crate::WorkbenchCancellationOutcome::Expired { .. }
        ));
        let different = WorkbenchRequest::from_cell_input("differentAction")
            .with_execution_id(execution.clone());
        assert_eq!(
            completed.lookup(&execution, &different, None),
            Err(super::WorkbenchReplayFailure::DifferentInput)
        );
        assert_eq!(
            completed.lookup(&WorkbenchExecutionId::from_digest([8; 16]), &request, None),
            Ok(None)
        );
    }

    #[test]
    fn reply_pending_refinement_requires_exact_terminal_and_confirmed_cleanup() {
        for terminal_first in [false, true] {
            for confirmed in [false, true] {
                let invocation = exomonad_tool::ToolInvocationContext::external(
                    "thread".into(),
                    "turn".into(),
                    "domain".into(),
                    Some("domain".into()),
                    None,
                );
                let sibling = exomonad_tool::ToolInvocationContext::external(
                    "thread".into(),
                    "turn".into(),
                    "sibling".into(),
                    Some("sibling".into()),
                    None,
                );
                let key = crate::resident_tools::WorkbenchCallKey::from(invocation.clone());
                let execution = WorkbenchExecutionId::from_digest([37; 16]);
                let request = WorkbenchRequest::from_cell_input("pure ()")
                    .with_execution_id(execution.clone());
                let mut journal = WorkbenchExecutions::default();
                journal.begin(&execution, request.clone(), Some(&key));
                assert!(!journal.invocation_is_terminal(&invocation));
                let result = Ok(crate::KernelStep::Continue(WorkbenchResponse {
                    publication: None,
                    status: WorkbenchRunStatus::Committed,
                    summary: None,
                    items: Vec::new(),
                    next_index: 1,
                    total: 1,
                }));
                let control = crate::WorkbenchExecutionControl::untracked();
                let exit = control.finish_cell(execution.clone(), &result, confirmed);
                let record = |journal: &mut WorkbenchExecutions| {
                    journal.record(
                        execution.clone(),
                        request.clone(),
                        Ok(WorkbenchResponse {
                            publication: None,
                            status: WorkbenchRunStatus::Committed,
                            summary: None,
                            items: Vec::new(),
                            next_index: 1,
                            total: 1,
                        }),
                        crate::WorkbenchCancellationOutcome::NotSleeping {
                            execution: execution.clone(),
                        },
                        Some(&key),
                    )
                };
                if terminal_first {
                    record(&mut journal);
                    assert!(!journal.invocation_is_terminal(&invocation));
                }
                journal.retain_cell_terminal(&execution, Some(&key), exit);
                assert_eq!(
                    journal.invocation_is_terminal(&invocation),
                    terminal_first && confirmed
                );
                if !terminal_first {
                    record(&mut journal);
                }
                assert_eq!(journal.invocation_is_terminal(&invocation), confirmed);
                assert!(!journal.invocation_is_terminal(&sibling));
                // Reading retained outcomes is not part of completion: an
                // unread, confirmed result is already safe for reply admission.
                assert!(journal
                    .lookup(&execution, &request, Some(&key))
                    .unwrap()
                    .is_some());
                assert_eq!(journal.invocation_is_terminal(&invocation), confirmed);
            }
        }
    }

    #[test]
    fn cell_terminal_gates_checkpoint_publication_until_confirmed_full_return() {
        let invocation = crate::resident_tools::WorkbenchCallKey::from(
            exomonad_tool::ToolInvocationContext::external(
                "thread".into(),
                "turn".into(),
                "call".into(),
                Some("call".into()),
                None,
            ),
        );
        let boundary = crate::ContextCheckpointBoundary::external(
            "thread".into(),
            "turn".into(),
            "call".into(),
        );
        let execution = WorkbenchExecutionId::from_digest([9; 16]);
        let request =
            WorkbenchRequest::from_cell_input("pure ()").with_execution_id(execution.clone());
        let mut journal = WorkbenchExecutions::default();
        journal.begin(&execution, request, Some(&invocation));
        assert!(
            !journal.cell_allows_publication(&boundary),
            "admitted call has no terminal yet"
        );
        let mut exit = crate::CellExit {
            execution: execution.clone(),
            cause: crate::CellExitCause::FullReturn,
            cleanup_confirmed: false,
        };
        journal.retain_cell_terminal(&execution, Some(&invocation), exit.clone());
        assert!(!journal.cell_allows_publication(&boundary));
        exit.cleanup_confirmed = true;
        journal.retain_cell_terminal(&execution, Some(&invocation), exit);
        assert!(journal.cell_allows_publication(&boundary));
        let sibling = crate::ContextCheckpointBoundary::external(
            "thread".into(),
            "turn".into(),
            "sibling".into(),
        );
        assert!(journal.cell_allows_publication(&sibling));
    }

    #[test]
    fn ordinary_hosted_cell_terminal_refuses_failure_cancellation_and_incomplete_returns() {
        let invocation = crate::resident_tools::WorkbenchCallKey::from(
            exomonad_tool::ToolInvocationContext::external(
                "thread".into(),
                "turn".into(),
                "call".into(),
                Some("call".into()),
                None,
            ),
        );
        let boundary = crate::ContextCheckpointBoundary::external(
            "thread".into(),
            "turn".into(),
            "call".into(),
        );
        let execution = WorkbenchExecutionId::from_digest([10; 16]);
        let actor = crate::ActorRef::first(crate::ActorId(1));
        let failed = Err(crate::KernelInvocationFailure::Failed {
            receipts: Vec::new(),
            actor,
            detail: "intentional runtime failure".into(),
            diagnostic: None,
        });
        let success = || {
            Ok(crate::KernelStep::Continue(WorkbenchResponse {
                publication: None,
                status: WorkbenchRunStatus::Committed,
                summary: None,
                items: Vec::new(),
                next_index: 1,
                total: 1,
            }))
        };
        let partial = Ok(crate::KernelStep::Continue(WorkbenchResponse {
            publication: None,
            status: WorkbenchRunStatus::Committed,
            summary: None,
            items: Vec::new(),
            next_index: 1,
            total: 2,
        }));
        for (reply, cleanup, cancelled, permits) in [
            (failed, true, false, false),
            (success(), true, true, false),
            (success(), false, false, false),
            (partial, true, false, false),
            (success(), true, false, true),
        ] {
            let control = crate::WorkbenchExecutionControl::untracked();
            assert!(!control.has_context_binding());
            let request =
                WorkbenchRequest::from_cell_input("pure True").with_execution_id(execution.clone());
            let mut journal = WorkbenchExecutions::default();
            journal.begin(&execution, request.clone(), Some(&invocation));
            let exit = crate::CellExit::from_reply(execution.clone(), &reply, cleanup, cancelled);
            journal.retain_cell_terminal(&execution, Some(&invocation), exit);
            // Recording the ordinary reply must retain the publication decision.
            let reply = reply.map(|step| match step {
                crate::KernelStep::Continue(response) => response,
                _ => unreachable!(),
            });
            journal.record(
                execution.clone(),
                request,
                reply,
                crate::WorkbenchCancellationOutcome::NotSleeping {
                    execution: execution.clone(),
                },
                Some(&invocation),
            );
            assert_eq!(journal.cell_allows_publication(&boundary), permits);
        }
    }

    struct CutoffBinding(parking_lot::Mutex<Option<crate::CellExit>>);

    impl crate::HostedContextBinding for CutoffBinding {
        fn admit(
            &self,
            _: &WorkbenchExecutionId,
            _: &exomonad_tool::ToolInvocationContext,
            _: tidepool_repr::PrincipalId,
        ) -> Result<(), tidepool_effect::error::EffectError> {
            Ok(())
        }
        fn prepare(
            &self,
            _: crate::ContextReq,
            _: tidepool_repr::PrincipalId,
            _: tidepool_repr::DataConTable,
        ) -> tidepool_effect::DeferredEffect {
            panic!("cutoff test does not evaluate effects")
        }
        fn cancel(&self) {}
        fn finish(&self, exit: crate::CellExit) {
            *self.0.lock() = Some(exit);
        }
    }

    #[test]
    fn context_binding_and_invocation_ledger_share_the_same_sealed_cell_exit() {
        use crate::HostedContextBinding;
        let invocation = crate::resident_tools::WorkbenchCallKey::from(
            exomonad_tool::ToolInvocationContext::external(
                "thread".into(),
                "turn".into(),
                "call".into(),
                Some("call".into()),
                None,
            ),
        );
        let boundary = crate::ContextCheckpointBoundary::external(
            "thread".into(),
            "turn".into(),
            "call".into(),
        );
        let execution = WorkbenchExecutionId::from_digest([26; 16]);
        for cancelled_before_finish in [false, true] {
            let control = crate::WorkbenchExecutionControl::untracked();
            let binding = Arc::new(CutoffBinding(parking_lot::Mutex::new(None)));
            control.bind_context(binding.clone());
            if cancelled_before_finish {
                assert!(control.request_cancellation());
            }
            let result = Ok(crate::KernelStep::Continue(WorkbenchResponse {
                publication: None,
                status: WorkbenchRunStatus::Committed,
                summary: None,
                items: Vec::new(),
                next_index: 1,
                total: 1,
            }));
            let exit = control.finish_cell(execution.clone(), &result, true);
            let request =
                WorkbenchRequest::from_cell_input("pure True").with_execution_id(execution.clone());
            let mut journal = WorkbenchExecutions::default();
            journal.begin(&execution, request, Some(&invocation));
            journal.retain_cell_terminal(&execution, Some(&invocation), exit.clone());
            binding.finish(exit.clone());
            assert!(
                !control.request_cancellation(),
                "the whole-cell cutoff is already sealed"
            );
            assert_eq!(*binding.0.lock(), Some(exit.clone()));
            assert_eq!(
                journal
                    .0
                    .get(&WorkbenchReplayKey::new(&execution, Some(&invocation)))
                    .unwrap()
                    .cell_terminal,
                Some(exit),
            );
            assert_eq!(
                journal.cell_allows_publication(&boundary),
                !cancelled_before_finish
            );
        }
    }

    #[test]
    fn interrupted_recovery_reads_only_the_exact_terminal_execution() {
        let invocation = crate::resident_tools::WorkbenchCallKey::from(
            exomonad_tool::ToolInvocationContext::external(
                "thread".into(),
                "turn".into(),
                "outer".into(),
                Some("outer".into()),
                None,
            ),
        );
        let execution = WorkbenchExecutionId::from_digest([3; 16]);
        let request =
            WorkbenchRequest::from_cell_input("unfold work").with_execution_id(execution.clone());
        let reply = Ok(WorkbenchResponse {
            status: WorkbenchRunStatus::Committed,
            summary: None,
            items: Vec::new(),
            next_index: 1,
            total: 1,
            publication: None,
        });
        let mut journal = WorkbenchExecutions::default();
        journal.begin(&execution, request.clone(), Some(&invocation));
        assert!(matches!(
            journal.at_boundary(&crate::ContextCheckpointBoundary::external(
                "thread".into(),
                "turn".into(),
                "outer".into()
            )),
            Some(WorkbenchBoundaryRecord::Unconfirmed)
        ));
        journal.record(
            execution.clone(),
            request,
            reply.clone(),
            crate::WorkbenchCancellationOutcome::NotSleeping {
                execution: execution.clone(),
            },
            Some(&invocation),
        );
        assert!(matches!(
            journal.at_boundary(&crate::ContextCheckpointBoundary::external("thread".into(), "turn".into(), "outer".into())),
            Some(WorkbenchBoundaryRecord::Terminal(found)) if found == reply
        ));
        assert!(journal
            .at_boundary(&crate::ContextCheckpointBoundary::external(
                "thread".into(),
                "turn".into(),
                "other".into()
            ))
            .is_none());
        assert!(journal
            .at_boundary(&crate::ContextCheckpointBoundary::external(
                "thread".into(),
                "later-turn".into(),
                "outer".into()
            ))
            .is_none());
    }

    #[test]
    fn several_nested_replies_do_not_prove_the_original_operation_result() {
        let mut journal = WorkbenchExecutions::default();
        let boundary = crate::ContextCheckpointBoundary::external(
            "thread".into(),
            "turn".into(),
            "outer".into(),
        );
        for (index, call) in ["nested-a", "nested-b"].into_iter().enumerate() {
            let invocation = crate::resident_tools::WorkbenchCallKey::from(
                exomonad_tool::ToolInvocationContext::external(
                    "thread".into(),
                    "turn".into(),
                    call.into(),
                    Some("outer".into()),
                    None,
                ),
            );
            let execution = WorkbenchExecutionId::from_digest([index as u8; 16]);
            let request =
                WorkbenchRequest::from_cell_input("pure ()").with_execution_id(execution.clone());
            let reply = Ok(WorkbenchResponse {
                status: WorkbenchRunStatus::Committed,
                summary: Some(call.into()),
                items: Vec::new(),
                next_index: 1,
                total: 1,
                publication: None,
            });
            journal.record(
                execution.clone(),
                request,
                reply,
                crate::WorkbenchCancellationOutcome::NotSleeping { execution },
                Some(&invocation),
            );
            assert!(matches!(
                journal.at_boundary(&boundary),
                Some(WorkbenchBoundaryRecord::Unconfirmed)
            ));
        }
        assert!(matches!(
            journal.at_boundary(&boundary),
            Some(WorkbenchBoundaryRecord::Unconfirmed)
        ));
    }
}
