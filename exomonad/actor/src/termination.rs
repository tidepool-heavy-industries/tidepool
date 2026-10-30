use std::sync::{Arc, OnceLock};

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use tokio::sync::watch;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActorExitKind {
    Completed,
    Failed,
    Cancelled,
    /// The host stopped this incarnation; durable recovery may admit a successor.
    Interrupted,
}

/// Immutable lifecycle result for one exact actor incarnation.
///
/// This serializable metadata describes lifecycle for Rust and Haskell actors.
/// Typed Haskell domain values are retained by `RetainedActorExit` as a
/// runtime-issued result snapshot, separately from generic Rust completion.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActorTerminal {
    pub kind: ActorExitKind,
    pub summary: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        serialize_with = "serialize_failure_diagnostic",
        deserialize_with = "deserialize_failure_diagnostic"
    )]
    pub diagnostic: Option<tidepool_toolchain::failclass::FailureEnvelope>,
}

const RETAINED_FAILURE_MESSAGE_BYTES: usize = 16 * 1024;

pub(crate) fn retain_failure_diagnostic(
    diagnostic: Option<tidepool_toolchain::failclass::FailureEnvelope>,
) -> Option<tidepool_toolchain::failclass::FailureEnvelope> {
    diagnostic.map(|mut diagnostic| {
        diagnostic.message = crate::workbench_display::bounded_output(
            &diagnostic.message,
            RETAINED_FAILURE_MESSAGE_BYTES,
        );
        diagnostic
    })
}

fn serialize_failure_diagnostic<S: serde::Serializer>(
    diagnostic: &Option<tidepool_toolchain::failclass::FailureEnvelope>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    use serde::ser::SerializeStruct;
    let Some(diagnostic) = diagnostic else {
        return serializer.serialize_none();
    };
    let mut state = serializer.serialize_struct("ActorFailureDiagnostic", 5)?;
    state.serialize_field("class", &diagnostic.class)?;
    state.serialize_field("phase", &diagnostic.phase)?;
    state.serialize_field("cause", &diagnostic.cause)?;
    state.serialize_field("compiler_close", &diagnostic.compiler_close)?;
    state.serialize_field("message", &diagnostic.message)?;
    state.end()
}

fn deserialize_failure_diagnostic<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<tidepool_toolchain::failclass::FailureEnvelope>, D::Error> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Fields {
        class: tidepool_toolchain::failclass::FailureClass,
        phase: tidepool_toolchain::failclass::Phase,
        cause: Option<tidepool_toolchain::failclass::CompileFailureCause>,
        compiler_close: Option<tidepool_extract_cmd::CompilerCloseDiagnostic>,
        message: String,
    }
    let fields = Option::<Fields>::deserialize(deserializer)?;
    Ok(retain_failure_diagnostic(fields.map(|fields| {
        tidepool_toolchain::failclass::FailureEnvelope {
            class: fields.class,
            phase: fields.phase,
            cause: fields.cause,
            compiler_close: fields.compiler_close,
            message: fields.message,
        }
    })))
}

impl ActorTerminal {
    pub fn new(kind: ActorExitKind, summary: impl Into<String>) -> Self {
        Self {
            kind,
            summary: summary.into(),
            diagnostic: None,
        }
    }

    pub(crate) fn failed(
        summary: String,
        diagnostic: Option<tidepool_toolchain::failclass::FailureEnvelope>,
    ) -> Self {
        Self {
            kind: ActorExitKind::Failed,
            summary,
            diagnostic,
        }
        .bound_diagnostic()
    }

    pub(crate) fn bound_diagnostic(mut self) -> Self {
        self.diagnostic = retain_failure_diagnostic(self.diagnostic);
        self
    }
}

/// Runtime lifecycle facts; `Live` does not claim application readiness.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub enum ActorLifecycle {
    Live,
    Exited(ActorTerminal),
}

type LifecycleSink = dyn Fn(ActorLifecycle) -> bool + Send + Sync;

/// Retaining the connection keeps publications attached. Its sink must only
/// admit a mailbox message: publication holds the lifecycle owner's lock.
pub struct ActorLifecycleConnection {
    _sink: Arc<LifecycleSink>,
}

struct LifecycleState {
    current: ActorLifecycle,
    connections: Vec<std::sync::Weak<LifecycleSink>>,
    result: Option<Arc<crate::owned_result::OwnedResultSnapshot>>,
}

impl LifecycleState {
    fn publish(&mut self, current: ActorLifecycle) {
        self.current = current;
        self.connections.retain(|connection| {
            connection
                .upgrade()
                .is_some_and(|sink| sink(self.current.clone()))
        });
        if matches!(self.current, ActorLifecycle::Exited(_)) {
            self.connections.clear();
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("actor exit was already published as {existing:?}")]
pub struct ActorExitAlreadyPublished {
    pub existing: ActorTerminal,
}

/// A pending close is recorded by the lifecycle owner before native work starts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CompilerWorkClose {
    Pending,
    Settled(tidepool_runtime::CompilerTransactionClose),
    Abandoned,
}

impl CompilerWorkClose {
    pub(crate) fn is_confirmed(&self) -> bool {
        match self {
            Self::Settled(close) => close.resources_retired(),
            Self::Pending | Self::Abandoned => false,
        }
    }
}

/// Read-only live evidence for one issued compiler obligation.
/// Cloning this handle retains evidence without granting stop or settlement authority.
#[derive(Clone, Debug)]
pub(crate) struct CompilerWorkObservation {
    state: Arc<Mutex<CompilerWorkState>>,
}

/// Registrations share source custody until the native owner confirms retirement
/// without unwinding. Physical close alone does not discharge source uncertainty.
#[derive(Debug)]
enum CompilerWorkState {
    Retained {
        close: CompilerWorkClose,
        source: OnceLock<ExecutionSourceOrigin>,
    },
    /// Immutable close evidence with no remaining registration source authority.
    Released(tidepool_runtime::CompilerTransactionClose),
}

impl CompilerWorkState {
    fn observation(&self) -> CompilerWorkClose {
        match self {
            Self::Retained { close, .. } => close.clone(),
            Self::Released(close) => CompilerWorkClose::Settled(close.clone()),
        }
    }

    fn retain_close(&mut self, close: CompilerWorkClose) {
        let Self::Retained {
            close: observed, ..
        } = self
        else {
            unreachable!("the affine compiler ticket already released its source")
        };
        *observed = close;
    }
}

impl CompilerWorkObservation {
    pub(crate) fn observation(&self) -> CompilerWorkClose {
        self.state.lock().observation()
    }
}

/// Stop control for the exact work whose observation it retains.
/// Stopping after compiler close still revokes that work's host admission.
#[derive(Clone, Debug)]
pub(crate) struct CompilerWorkControl {
    observation: CompilerWorkObservation,
    cancellation: tidepool_runtime::CompilerTransactionCancellation,
}

impl CompilerWorkControl {
    pub(crate) fn observation(&self) -> CompilerWorkObservation {
        self.observation.clone()
    }

    pub(crate) fn cancel(&self) {
        self.cancellation.cancel();
    }

    fn cancel_pending(&self) {
        self.cancellation.cancel_host_admission();
        if matches!(
            self.observation.state.lock().observation(),
            CompilerWorkClose::Pending
        ) {
            self.cancellation.cancel();
        }
    }
}

#[derive(Clone, Debug)]
enum CompilerWorkAccess {
    Controlled(CompilerWorkControl),
    Observed(CompilerWorkObservation),
}

/// One recipient's registration; purpose never changes a peer's registration.
#[derive(Clone, Debug)]
pub(crate) struct CompilerWorkRegistration {
    access: CompilerWorkAccess,
    purpose: CompilerWorkPurpose,
}

/// Issuer-derived provenance for existing execution and compiler memberships.
/// An unset slot remains unclassified; custody or cleanup purpose cannot imply
/// that an operation is independent of a selected source.
#[derive(Clone, Debug)]
pub(crate) enum ExecutionSourceOrigin {
    Neutral,
    Actor(crate::resident_workbench::generation_admission::SourceDependency),
    Original(Arc<tidepool_runtime::session::RuntimeOriginalSource>),
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum ExecutionSourceBindingError {
    #[error(transparent)]
    Admission(#[from] crate::resident_workbench::generation_admission::GenerationAdmissionError),
    #[error("a neutral resource owner cannot become a source execution")]
    NeutralOwner,
    #[error("the execution already selected a different source owner")]
    DifferentSource,
}

impl ExecutionSourceBindingError {
    pub(crate) fn into_source_error(self) -> tidepool_runtime::session::SourceAdmissionError {
        match self {
            Self::Admission(error) => error,
            Self::NeutralOwner => {
                tidepool_runtime::session::SourceAdmissionError::NeutralSourceOwner
            }
            Self::DifferentSource => {
                tidepool_runtime::session::SourceAdmissionError::DifferentOriginalSource
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum GenerationCompilerSource {
    Dependent,
    Unclassified,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct GenerationCompilerObservation {
    pub(crate) registration: usize,
    pub(crate) close: CompilerWorkClose,
    pub(crate) source: GenerationCompilerSource,
}

impl ExecutionSourceOrigin {
    fn same_issuer(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Neutral, Self::Neutral) => true,
            (Self::Actor(left), Self::Actor(right)) => left == right,
            (Self::Original(left), Self::Original(right)) => Arc::ptr_eq(left, right),
            _ => false,
        }
    }

    fn bind_admitted(self, slot: &OnceLock<Self>) -> Result<(), ExecutionSourceBindingError> {
        match slot.set(self) {
            Ok(()) => Ok(()),
            Err(origin) => match slot.get() {
                Some(selected) if selected.same_issuer(&origin) => Ok(()),
                Some(Self::Neutral) => Err(ExecutionSourceBindingError::NeutralOwner),
                _ => Err(ExecutionSourceBindingError::DifferentSource),
            },
        }
    }

    pub(crate) fn bind_actor(
        slot: &OnceLock<Self>,
        source: crate::resident_workbench::generation_admission::SourceDependency,
    ) -> Result<(), ExecutionSourceBindingError> {
        source
            .clone()
            .with_open_admission(|| Self::Actor(source).bind_admitted(slot))?
    }

    pub(crate) fn bind_original(
        slot: &OnceLock<Self>,
        source: Arc<tidepool_runtime::session::RuntimeOriginalSource>,
    ) -> Result<(), ExecutionSourceBindingError> {
        source
            .clone()
            .with_open_source_admission(|| Self::Original(source).bind_admitted(slot))?
    }
    pub(crate) fn depends_on(
        &self,
        dependency: &crate::resident_workbench::generation_admission::GenerationDependency,
    ) -> bool {
        match self {
            Self::Neutral => false,
            Self::Actor(source) => source.depends_on(dependency),
            Self::Original(source) => source
                .source_admission()
                .depends_on(dependency.runtime_admission()),
        }
    }

    pub(crate) fn is_unclassified(&self) -> bool {
        matches!(
            self,
            Self::Actor(
                crate::resident_workbench::generation_admission::SourceDependency::Unqualified
            )
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CompilerWorkPurpose {
    Active,
    Finalization,
}

impl CompilerWorkRegistration {
    pub(crate) fn generation_observation(
        &self,
        dependency: &crate::resident_workbench::generation_admission::GenerationDependency,
        registration: usize,
    ) -> Option<GenerationCompilerObservation> {
        let observer = self.observer();
        let state = observer.state.lock();
        let CompilerWorkState::Retained { close, source } = &*state else {
            return None;
        };
        let origin = source.get();
        if origin.is_some_and(|origin| !origin.is_unclassified() && !origin.depends_on(dependency))
        {
            return None;
        }
        Some(GenerationCompilerObservation {
            registration,
            close: close.clone(),
            source: if origin.is_none_or(|origin| origin.is_unclassified()) {
                GenerationCompilerSource::Unclassified
            } else {
                GenerationCompilerSource::Dependent
            },
        })
    }

    pub(crate) fn observation(&self) -> CompilerWorkClose {
        match &self.access {
            CompilerWorkAccess::Controlled(control) => control.observation.observation(),
            CompilerWorkAccess::Observed(observation) => observation.observation(),
        }
    }

    pub(crate) fn observer(&self) -> CompilerWorkObservation {
        match &self.access {
            CompilerWorkAccess::Controlled(control) => control.observation(),
            CompilerWorkAccess::Observed(observation) => observation.clone(),
        }
    }

    fn observation_only(&self) -> Self {
        Self {
            access: CompilerWorkAccess::Observed(self.observer()),
            purpose: self.purpose,
        }
    }

    pub(crate) fn request_cancellation(&self) {
        match &self.access {
            CompilerWorkAccess::Controlled(control) => control.cancel_pending(),
            CompilerWorkAccess::Observed(_) => {}
        }
    }
}

/// Affine native-work obligation, issued only after real owner admission.
/// Its blocking owner settles even without a waiter; unconsumed drop is abandonment.
#[must_use]
pub(crate) struct CompilerWorkTicket {
    control: CompilerWorkControl,
    settled: bool,
    owner: crate::resident_workbench::CompilerCloseOwner,
    source_claim: Option<crate::resident_workbench::generation_admission::SourceClaim>,
    lazy_source_claims:
        Arc<Mutex<Vec<crate::resident_workbench::generation_admission::SourceClaim>>>,
    // Source claims and close publication settle before the final work lease.
    residency: Option<tidepool_runtime::session::ResidentSessionResidency>,
}

/// Actual runtime work supplies its existing checkout-issued lease.
pub(crate) trait ResidentCompilerWork {
    fn residency(&self) -> &tidepool_runtime::session::ResidentSessionResidency;
}

impl ResidentCompilerWork for tidepool_runtime::session::AdmittedPublishedSourceWorld {
    fn residency(&self) -> &tidepool_runtime::session::ResidentSessionResidency {
        self.residency()
    }
}
impl ResidentCompilerWork for tidepool_runtime::session::AdmittedInspectionWorld {
    fn residency(&self) -> &tidepool_runtime::session::ResidentSessionResidency {
        self.residency()
    }
}
impl ResidentCompilerWork for tidepool_runtime::session::PrivatePreparationWork {
    fn residency(&self) -> &tidepool_runtime::session::ResidentSessionResidency {
        self.residency()
    }
}
impl ResidentCompilerWork for tidepool_runtime::session::CellAdmissionWork {
    fn residency(&self) -> &tidepool_runtime::session::ResidentSessionResidency {
        self.residency()
    }
}

/// One actual work carrier and its independently retained compiler obligation.
/// Unused work drops its source owners before ticket abandonment releases custody.
#[must_use]
pub(crate) struct ResidentCompilerWorkTicket<W: ResidentCompilerWork> {
    work: W,
    ticket: CompilerWorkTicket,
}

#[derive(Clone, Copy)]
pub(crate) enum CompilerWorkAdmission {
    Active,
    Publication,
}

impl crate::capabilities::CompilerAdmission for crate::capabilities::CompilerAdmissionService {
    fn admit_work(
        &self,
        owner: &crate::resident_workbench::CompilerCloseOwner,
        source: Option<ExecutionSourceOrigin>,
    ) -> Result<CompilerWorkTicket, crate::ResidentActorWorkbenchError> {
        CompilerWorkTicket::admit(owner.clone(), CompilerWorkAdmission::Active, source)
    }

    fn admit_publication(
        &self,
        owner: &crate::resident_workbench::CompilerCloseOwner,
        source: Option<ExecutionSourceOrigin>,
    ) -> Result<CompilerWorkTicket, crate::ResidentActorWorkbenchError> {
        CompilerWorkTicket::admit(owner.clone(), CompilerWorkAdmission::Publication, source)
    }
}

impl crate::resident_workbench::CompilerCloseOwner {
    fn register_receipt(
        &self,
        receipt: CompilerWorkRegistration,
        admission: CompilerWorkAdmission,
    ) -> bool {
        match self {
            Self::ActorLifecycle(owner) => owner.register_compiler_work(receipt),
            Self::ActorFinalization(owner) => owner.register_compiler_finalization_work(receipt),
            Self::SharedPreparation { producer, observer } => {
                producer.register_compiler_work(receipt.clone())
                    && observer.register_receipt(receipt.observation_only(), admission)
            }
            Self::Hosted(owner) => owner.register_compiler_work(receipt),
            Self::Invocation { work, control } => {
                let admitted = match admission {
                    CompilerWorkAdmission::Active => work.register_compiler_work(receipt.clone()),
                    CompilerWorkAdmission::Publication => {
                        work.register_publication_compiler_work(receipt.clone())
                    }
                };
                admitted
                    && control
                        .as_ref()
                        .is_none_or(|owner| owner.register_compiler_work(receipt))
            }
        }
    }
}

impl CompilerWorkTicket {
    /// The continuation issuer supplies its exact parked-program source. The
    /// recipient's current source is not an acceptable substitute.
    pub(crate) fn bind_original_source(
        &self,
        source: Arc<tidepool_runtime::session::RuntimeOriginalSource>,
    ) -> Result<(), ExecutionSourceBindingError> {
        // Binding and settlement belong to this affine ticket; consuming the
        // ticket to close it prevents any subsequent source binding.
        source.clone().with_open_source_admission(|| {
            let state = self.control.observation.state.lock();
            let CompilerWorkState::Retained { source: slot, .. } = &*state else {
                unreachable!("source binding borrows the unsettled affine compiler ticket")
            };
            ExecutionSourceOrigin::Original(source).bind_admitted(slot)
        })?
    }

    fn admit(
        owner: crate::resident_workbench::CompilerCloseOwner,
        admission: CompilerWorkAdmission,
        source: Option<ExecutionSourceOrigin>,
    ) -> Result<Self, crate::ResidentActorWorkbenchError> {
        let control = CompilerWorkControl {
            observation: CompilerWorkObservation {
                state: Arc::new(Mutex::new(CompilerWorkState::Retained {
                    close: CompilerWorkClose::Pending,
                    source: source.map_or_else(OnceLock::new, OnceLock::from),
                })),
            },
            cancellation: tidepool_runtime::CompilerTransactionCancellation::new(),
        };
        let registration = CompilerWorkRegistration {
            access: CompilerWorkAccess::Controlled(control.clone()),
            purpose: CompilerWorkPurpose::Active,
        };
        let ticket = Self {
            control,
            settled: false,
            owner,
            source_claim: None,
            lazy_source_claims: Arc::new(Mutex::new(Vec::new())),
            residency: None,
        };
        if ticket.owner.register_receipt(registration, admission) {
            return Ok(ticket);
        }
        // No native work started; settle references retained by partial admission.
        ticket.consume_close(tidepool_runtime::CompilerTransactionClose::NotStarted);
        Err(crate::ResidentActorWorkbenchError::CompilerCleanupAdmissionClosed)
    }

    pub(crate) fn control(&self) -> CompilerWorkControl {
        self.control.clone()
    }

    pub(crate) fn run_source_transaction<H, O, T>(
        session: &mut tidepool_runtime::session::ResidentSession<H, O>,
        ticket: Self,
        dependency: &crate::resident_workbench::generation_admission::SourceDependency,
        action: impl FnOnce(
            &mut tidepool_runtime::session::ResidentSession<H, O>,
            &mut dyn FnMut(tidepool_runtime::CompilerTransactionClose),
        ) -> T,
    ) -> Result<T, crate::resident_workbench::generation_admission::GenerationAdmissionError>
    where
        H: tidepool_effect::dispatch::DispatchEffect<O> + Send,
        O: tidepool_runtime::session::OutputSink + Sync,
    {
        let source = match dependency.source_lease() {
            Ok(source) => source,
            Err(error) => {
                ticket.consume_close(tidepool_runtime::CompilerTransactionClose::NotStarted);
                return Err(error);
            }
        };
        let hook = ticket.source_admission_hook(dependency.clone());
        let cancellation = ticket.control.cancellation.clone();
        session
            .with_source_compiler_transaction(
                source.original_source().clone(),
                tidepool_toolchain::artifacts::CompileWorkload::Foreground,
                cancellation,
                Some(hook),
                move |close| ticket.consume_close(close),
                action,
            )
            .map(|settled| settled.into_outcome().action)
    }

    pub(crate) fn run_original_source_transaction<H, O, T>(
        session: &mut tidepool_runtime::session::ResidentSession<H, O>,
        ticket: Self,
        source: Arc<tidepool_runtime::session::RuntimeOriginalSource>,
        action: impl FnOnce(
            &mut tidepool_runtime::session::ResidentSession<H, O>,
            &mut dyn FnMut(tidepool_runtime::CompilerTransactionClose),
        ) -> T,
    ) -> Result<T, crate::resident_workbench::generation_admission::GenerationAdmissionError>
    where
        H: tidepool_effect::dispatch::DispatchEffect<O> + Send,
        O: tidepool_runtime::session::OutputSink + Sync,
    {
        if let Err(error) = ticket.bind_original_source(source.clone()) {
            ticket.consume_close(tidepool_runtime::CompilerTransactionClose::NotStarted);
            return Err(error.into_source_error());
        }
        let cancellation = ticket.control.cancellation.clone();
        session
            .with_source_compiler_transaction(
                source,
                tidepool_toolchain::artifacts::CompileWorkload::Foreground,
                cancellation,
                None,
                move |close| ticket.consume_close(close),
                action,
            )
            .map(|settled| settled.into_outcome().action)
    }

    pub(crate) fn run_original_source_compiler_phase<T>(
        self,
        source: Arc<tidepool_runtime::session::RuntimeOriginalSource>,
        workload: tidepool_toolchain::artifacts::CompileWorkload,
        action: impl FnOnce(
            &tidepool_runtime::session::RuntimeSourceCompilerTransaction,
            &mut dyn FnMut(tidepool_runtime::CompilerTransactionClose),
        ) -> T,
    ) -> Result<
        tidepool_runtime::CompilerTransactionSettled<T>,
        crate::resident_workbench::generation_admission::GenerationAdmissionError,
    > {
        if let Err(error) = self.bind_original_source(source.clone()) {
            self.consume_close(tidepool_runtime::CompilerTransactionClose::NotStarted);
            return Err(error.into_source_error());
        }
        let cancellation = self.control.cancellation.clone();
        source.with_source_compiler_transaction(
            workload,
            cancellation,
            None,
            move |close| self.consume_close(close),
            action,
        )
    }

    fn run_source_compiler_phase<T>(
        self,
        dependency: &crate::resident_workbench::generation_admission::SourceDependency,
        workload: tidepool_toolchain::artifacts::CompileWorkload,
        action: impl FnOnce(
            &tidepool_runtime::session::RuntimeSourceCompilerTransaction,
            &mut dyn FnMut(tidepool_runtime::CompilerTransactionClose),
        ) -> T,
    ) -> Result<
        tidepool_runtime::CompilerTransactionSettled<T>,
        crate::resident_workbench::generation_admission::GenerationAdmissionError,
    > {
        let source = match dependency.source_lease() {
            Ok(source) => source,
            Err(error) => {
                self.consume_close(tidepool_runtime::CompilerTransactionClose::NotStarted);
                return Err(error);
            }
        };
        let hook = self.source_admission_hook(dependency.clone());
        let cancellation = self.control.cancellation.clone();
        source.with_source_compiler_transaction(
            workload,
            cancellation,
            Some(hook),
            move |close| self.consume_close(close),
            action,
        )
    }

    /// Pair actual runtime work before handing it to a blocking task.
    pub(crate) fn for_resident_work<W: ResidentCompilerWork>(
        mut self,
        work: W,
    ) -> ResidentCompilerWorkTicket<W> {
        self.residency = Some(work.residency().clone());
        ResidentCompilerWorkTicket { work, ticket: self }
    }

    pub(crate) fn source_admission_hook(
        &self,
        dependency: crate::resident_workbench::generation_admission::SourceDependency,
    ) -> tidepool_runtime::session::SourceAdmissionHook {
        let claims = self.lazy_source_claims.clone();
        let admitted = Mutex::new(false);
        Arc::new(move || {
            let mut admitted = admitted.lock();
            if !*admitted {
                if let Some(claim) = dependency.claim_actor_world()? {
                    claims.lock().push(claim);
                }
                *admitted = true;
            }
            Ok(())
        })
    }

    pub(crate) fn with_source_claim(
        mut self,
        claim: Option<crate::resident_workbench::generation_admission::SourceClaim>,
    ) -> Self {
        self.source_claim = claim;
        self
    }

    pub(crate) fn run<T>(
        self,
        action: impl FnOnce(&mut dyn FnMut(tidepool_runtime::CompilerTransactionClose)) -> T,
    ) -> T {
        self.run_with_close(action).into_outcome().action
    }

    pub(crate) fn run_with_close<T>(
        self,
        action: impl FnOnce(&mut dyn FnMut(tidepool_runtime::CompilerTransactionClose)) -> T,
    ) -> tidepool_runtime::CompilerTransactionSettled<T> {
        self.run_for_workload_with_close(
            tidepool_toolchain::artifacts::CompileWorkload::Foreground,
            action,
        )
    }

    /// Own the complete compiler scope with its declared admission workload.
    /// Borrowed commands inside the action do not settle this ticket early.
    pub(crate) fn run_for_workload<T>(
        self,
        workload: tidepool_toolchain::artifacts::CompileWorkload,
        action: impl FnOnce(&mut dyn FnMut(tidepool_runtime::CompilerTransactionClose)) -> T,
    ) -> T {
        self.run_for_workload_with_close(workload, action)
            .into_outcome()
            .action
    }

    fn run_for_workload_with_close<T>(
        self,
        workload: tidepool_toolchain::artifacts::CompileWorkload,
        action: impl FnOnce(&mut dyn FnMut(tidepool_runtime::CompilerTransactionClose)) -> T,
    ) -> tidepool_runtime::CompilerTransactionSettled<T> {
        let cancellation = self.control.cancellation.clone();
        tidepool_runtime::settle_compiler_transaction_cancellable_for_workload(
            workload,
            cancellation,
            move |close| self.consume_close(close),
            action,
        )
    }

    fn consume_close(mut self, close: tidepool_runtime::CompilerTransactionClose) {
        if !close.resources_retired() || std::thread::panicking() {
            for claim in self.lazy_source_claims.lock().drain(..) {
                claim.retain_unconfirmed();
            }
            if let Some(claim) = self.source_claim.take() {
                claim.retain_unconfirmed();
            }
        }
        let confirmed = close.resources_retired() && !std::thread::panicking();
        let source = {
            let mut state = self.control.observation.state.lock();
            if confirmed {
                Some(std::mem::replace(
                    &mut *state,
                    CompilerWorkState::Released(close),
                ))
            } else {
                state.retain_close(CompilerWorkClose::Settled(close));
                None
            }
        };
        self.settled = true;
        if confirmed {
            let claims = std::mem::take(&mut *self.lazy_source_claims.lock());
            drop(claims);
            drop(self.source_claim.take());
        }
        // Source destruction can release lexical scopes and reenter cleanup.
        // Publish settlement and release every owner lock before that drop,
        // then wake observers after the registration has released its custody.
        drop(source);
        self.owner.close_settled();
    }
}

impl<W: ResidentCompilerWork> ResidentCompilerWorkTicket<W> {
    pub(crate) fn control(&self) -> CompilerWorkControl {
        self.ticket.control()
    }

    pub(crate) fn run_source_compiler_phase<T>(
        self,
        dependency: &crate::resident_workbench::generation_admission::SourceDependency,
        workload: tidepool_toolchain::artifacts::CompileWorkload,
        action: impl FnOnce(
            &tidepool_runtime::session::RuntimeSourceCompilerTransaction,
            W,
            &mut dyn FnMut(tidepool_runtime::CompilerTransactionClose),
        ) -> T,
    ) -> Result<
        tidepool_runtime::CompilerTransactionSettled<T>,
        crate::resident_workbench::generation_admission::GenerationAdmissionError,
    > {
        // The close sink consumes the ticket before the source transaction's
        // own context and hook drop. Retain work through that entire return or
        // unwind, independently of portable source references held by callers.
        let _residency = self.work.residency().clone();
        let Self { work, ticket } = self;
        ticket.run_source_compiler_phase(dependency, workload, |owner, close| {
            action(owner, work, close)
        })
    }
    pub(crate) fn run<T>(
        self,
        action: impl FnOnce(W, &mut dyn FnMut(tidepool_runtime::CompilerTransactionClose)) -> T,
    ) -> T {
        let _residency = self.work.residency().clone();
        let Self { work, ticket } = self;
        ticket.run(|close| action(work, close))
    }
}

impl Drop for CompilerWorkTicket {
    fn drop(&mut self) {
        if !self.settled {
            for claim in self.lazy_source_claims.lock().drain(..) {
                claim.retain_unconfirmed();
            }
            if let Some(claim) = self.source_claim.take() {
                claim.retain_unconfirmed();
            }
            self.control
                .observation
                .state
                .lock()
                .retain_close(CompilerWorkClose::Abandoned);
            self.owner.close_settled();
        }
    }
}

/// The current invocation's compiler cleanup authority. Capturing it preserves
/// the existing lifecycle owner when native work outlives its async waiter.
#[derive(Clone)]
pub struct ActorCompilerCloseOwner {
    scope: crate::capabilities::CompilerOwnerScope,
}

impl ActorCompilerCloseOwner {
    pub fn current() -> Result<Self, crate::ResidentActorWorkbenchError> {
        crate::capabilities::CompilerOwnerScope::current().map(|scope| Self { scope })
    }

    pub fn run<T>(
        &self,
        action: impl FnOnce(&mut dyn FnMut(tidepool_runtime::CompilerTransactionClose)) -> T,
    ) -> Result<tidepool_runtime::CompilerTransactionOutcome<T>, crate::ResidentActorWorkbenchError>
    {
        Ok(self
            .scope
            .admit_work()?
            .run_with_close(action)
            .into_outcome())
    }
}

/// A run-issued client. Cloning it cannot close the producer lifetime.
#[derive(Clone)]
pub struct CompilerPreparationClient {
    retained: RetainedActorExit,
    preparation: Arc<crate::agent_spec::preparation::ToolsetPreparation>,
    source_dependency: Option<crate::resident_workbench::generation_admission::SourceDependency>,
}

impl CompilerPreparationClient {
    #[cfg(test)]
    pub(crate) fn with_live_source_settlement<R>(&self, settle: impl FnOnce() -> R) -> Option<R> {
        self.retained.with_live_source_settlement(settle)
    }

    pub(crate) fn claim<T>(
        &self,
        claim: impl FnOnce() -> T,
    ) -> Result<T, crate::ResidentActorWorkbenchError> {
        let claim = || {
            let shutdown = self.retained.state.requested_shutdown.lock();
            let admission = self.retained.state.cleanup.lock();
            if shutdown.is_some() || admission.compiler_admission != CompilerAdmission::Active {
                return Err(crate::ResidentActorWorkbenchError::CompilerCleanupAdmissionClosed);
            }
            Ok(claim())
        };
        match &self.source_dependency {
            Some(dependency) => dependency.with_open_admission(claim)?,
            None => claim(),
        }
    }

    pub(crate) fn with_source_dependency(
        mut self,
        dependency: &crate::resident_workbench::generation_admission::SourceDependency,
    ) -> Self {
        self.source_dependency = Some(dependency.clone());
        self
    }

    pub(crate) fn compiler_scope(
        &self,
        owner: crate::capabilities::CompilerOwnerScope,
    ) -> crate::capabilities::CompilerOwnerScope {
        match &self.source_dependency {
            Some(dependency) => owner.with_source_dependency(dependency),
            None => owner,
        }
    }

    pub(crate) fn preparation(&self) -> Arc<crate::agent_spec::preparation::ToolsetPreparation> {
        Arc::clone(&self.preparation)
    }

    pub(crate) fn producer(&self) -> RetainedActorExit {
        self.retained.clone()
    }
}

/// A compiler preparation lifetime before any actor is admitted. Retain this
/// owner independently of its cancelable operation future.
pub struct CompilerPreparationOwner {
    retained: RetainedActorExit,
    preparation: Arc<crate::agent_spec::preparation::ToolsetPreparation>,
    services: crate::capabilities::WorkbenchServices,
}

impl Default for CompilerPreparationOwner {
    fn default() -> Self {
        Self::new()
    }
}

impl CompilerPreparationOwner {
    pub fn new() -> Self {
        Self {
            retained: RetainedActorExit::new(),
            preparation: Arc::new(crate::agent_spec::preparation::ToolsetPreparation::default()),
            services: crate::capabilities::WorkbenchServices::new(),
        }
    }

    /// Run a fresh root factory once, settle its actual preparation END, then
    /// install fresh startup under a distinct runtime source transaction.
    /// Recovery retains the recipe until the actual owner transfer commits.
    /// Authored code remains unexecuted until committed actor admission.
    pub fn prepare_resident_root<H, O, T: 'static>(
        self,
        factory: impl FnOnce(
            &mut dyn FnMut(tidepool_runtime::CompilerTransactionClose),
        ) -> Result<
            (
                crate::ActorDescriptor,
                tidepool_runtime::session::ResidentSession<H, O>,
                Arc<tidepool_runtime::session::CompiledTurn>,
                Option<tidepool_runtime::session::RecoveryPublicOwner>,
                T,
            ),
            Box<dyn std::error::Error>,
        >,
    ) -> Result<
        (crate::ResidentActorRoot<H, O>, T),
        crate::resident_actor::ResidentRootPreparationFailure<H, O, T>,
    >
    where
        H: tidepool_effect::dispatch::DispatchEffect<O> + Send + 'static,
        O: tidepool_runtime::session::OutputSink + Sync + 'static,
    {
        use crate::resident_actor::root_preparation::{RootPreparationDraft, RootStartupCode};
        let mut guard = PreparationAdmissionGuard {
            owner: self.retained.clone(),
            completed: false,
        };
        let owner =
            crate::resident_workbench::CompilerCloseOwner::ActorLifecycle(self.retained.clone());
        let owner = self.services.with_compiler_owner(owner).for_preparation();
        if tidepool_runtime::CompilerTransactionOrigin::current().is_some() {
            return Err(crate::resident_actor::ResidentRootPreparationFailure {
                cause: Box::new(
                    tidepool_runtime::session::SourceAdmissionError::ForeignTransaction,
                ),
                close: None,
                draft: None,
                preparation: self,
            });
        }
        let ticket = match owner.admit_work() {
            Ok(ticket) => ticket,
            Err(error) => {
                return Err(crate::resident_actor::ResidentRootPreparationFailure {
                    cause: Box::new(error),
                    close: None,
                    draft: None,
                    preparation: self,
                })
            }
        };
        let settled = ticket.run_with_close(factory);
        let preparation_close = CompilerWorkClose::Settled(settled.close().clone());
        let cancellation = settled.host_admission_cancellation().cloned();
        let output = settled.into_outcome().action;
        let (descriptor, machine, program, predecessor, metadata) = match output {
            Ok(output) => output,
            Err(error) => {
                return Err(crate::resident_actor::ResidentRootPreparationFailure {
                    cause: error,
                    close: Some(preparation_close),
                    draft: None,
                    preparation: self,
                })
            }
        };
        let mut draft = Box::new(RootPreparationDraft {
            descriptor,
            machine,
            program,
            predecessor,
            metadata,
            startup: None,
        });
        let mut observed_close = preparation_close;
        let mut installation_cancellation = None;
        let result: Result<
            tidepool_runtime::HostAdmissionCancellation,
            Box<dyn std::error::Error>,
        > = (|| {
            if !matches!(
                observed_close,
                CompilerWorkClose::Settled(
                    tidepool_runtime::CompilerTransactionClose::Clean
                        | tidepool_runtime::CompilerTransactionClose::NotStarted
                )
            ) {
                return Err(std::io::Error::other(
                    "root preparation did not reach a successful END",
                )
                .into());
            }
            let cancellation = cancellation.ok_or_else(|| {
                std::io::Error::other("root preparation lost its cancellation owner")
            })?;
            cancellation.checkpoint()?;
            if !matches!(
                draft.descriptor.source_dependency(),
                crate::resident_workbench::generation_admission::SourceDependency::Unqualified
            ) || draft.descriptor.creator().is_some()
                || draft.descriptor.supervisor_parent().is_some()
                || draft.descriptor.context_parent().is_some()
                || draft.descriptor.checkpoint_boundary().is_some()
            {
                return Err(std::io::Error::other(
                    "root factory must return a fresh independent recipe",
                )
                .into());
            }
            if draft.machine.is_bootstrapped() {
                return Err(std::io::Error::other(
                    "root factory returned an already installed machine",
                )
                .into());
            }
            let placement = draft.descriptor.placement();
            if draft
                .machine
                .compile_view_in(placement.lexical_scope)
                .is_none_or(|view| view.session() != placement.session)
            {
                return Err(std::io::Error::other(
                    "root recipe placement differs from its actual session",
                )
                .into());
            }
            if placement.lexical_scope == tidepool_codegen::scope::ScopeId::ROOT {
                return Err(std::io::Error::other(
                    "root factory did not resolve its final lexical scope",
                )
                .into());
            }
            draft.machine.set_actor_execution(
                tidepool_runtime::session::SessionRunContext {
                    lexical_scope: placement.lexical_scope,
                    resource_scope: placement.resource_scope,
                    ..tidepool_runtime::session::SessionRunContext::ROOT
                },
                tidepool_effect::EffectRunPolicy::HandleOrSuspend,
                tidepool_effect::LivePayloadPolicy::HASKELL_EFFECT_VALUE,
            )?;
            let recovery = draft.machine.recovered_domain_presence()?;
            if draft.descriptor.persistence_policy() == crate::ActorPersistencePolicy::Durable
                && recovery.is_none()
            {
                return Err(std::io::Error::other(
                    "durable root factory has no attached recovery domain",
                )
                .into());
            }
            if let Some(predecessor) = &draft.predecessor {
                if !draft.machine.validate_recovered_public_owner(predecessor)? {
                    return Err(std::io::Error::other(
                        "root predecessor is not the attached recovered public owner",
                    )
                    .into());
                }
                if draft
                    .program
                    .ordinary_original_compile_input()
                    .and_then(|proof| proof.replay_eligible_identity())
                    .is_none()
                {
                    return Err(std::io::Error::other(
                        "recovered startup requires exact original compile identity",
                    )
                    .into());
                }
                draft
                    .machine
                    .seal_recovery_initialization_scope(placement.lexical_scope)?;
                draft.startup = Some(RootStartupCode::Recovered(Arc::clone(&draft.program)));
            } else {
                if recovery == Some(tidepool_runtime::session::RecoveredDomainPresence::Published) {
                    return Err(std::io::Error::other(
                        "published root recovery requires its exact predecessor",
                    )
                    .into());
                }
                draft.descriptor = draft.descriptor.clone().admit_independent_world();
                let dependency = draft.descriptor.source_dependency().clone();
                dependency.adopt_final_scope(&mut draft.machine, placement.lexical_scope)?;
                let ticket = owner.admit_continuation()?;
                let observation = ticket.control.observation();
                let installation_cancel = ticket.control.cancellation.host_admission_cancellation();
                let entry = CompilerWorkTicket::run_source_transaction(
                    &mut draft.machine,
                    ticket,
                    &dependency,
                    |session, _| session.prepare_startup_entry(draft.program.code()),
                );
                observed_close = observation.observation();
                draft.startup = Some(RootStartupCode::Installed(entry??));
                if !matches!(
                    observed_close,
                    CompilerWorkClose::Settled(
                        tidepool_runtime::CompilerTransactionClose::Clean
                            | tidepool_runtime::CompilerTransactionClose::NotStarted
                    )
                ) {
                    return Err(std::io::Error::other(
                        "root startup installation did not reach a successful END",
                    )
                    .into());
                }
                installation_cancel.checkpoint()?;
                installation_cancellation = Some(installation_cancel);
                if draft.descriptor.persistence_policy() == crate::ActorPersistencePolicy::Durable {
                    draft
                        .machine
                        .seal_recovery_initialization_scope(placement.lexical_scope)?;
                }
            }
            cancellation.checkpoint()?;
            Ok(cancellation)
        })();
        let cancellation = match result {
            Ok(cancellation) => cancellation,
            Err(error) => {
                return Err(crate::resident_actor::ResidentRootPreparationFailure {
                    cause: error,
                    close: Some(observed_close),
                    draft: Some(draft),
                    preparation: self,
                })
            }
        };
        // Recovery has no issuing lexical lease until the real transfer commits.
        draft.descriptor = draft.descriptor.admit_independent_world();
        guard.completed = true;
        drop(guard);
        Ok(draft.issue(self, cancellation, installation_cancellation))
    }

    pub(crate) fn client(&self) -> CompilerPreparationClient {
        CompilerPreparationClient {
            retained: self.retained.clone(),
            preparation: Arc::clone(&self.preparation),
            source_dependency: None,
        }
    }

    pub(crate) fn close(&self) {
        self.retained.request_shutdown(ActorTerminal::new(
            ActorExitKind::Cancelled,
            "compiler preparation lifetime closed",
        ));
        self.retained.close_compiler_admission();
    }

    /// The guard is created before the future, so even an unpolled scope closes
    /// admission and cancels physical work. Individual waiters do not own it.
    pub fn scope_with_client<T, F: std::future::Future<Output = T>>(
        &mut self,
        operation: impl FnOnce(CompilerPreparationClient) -> F,
    ) -> impl std::future::Future<Output = CompilerPreparationOutcome<T>> {
        let guard = PreparationAdmissionGuard {
            owner: self.retained.clone(),
            completed: false,
        };
        let cleanup = self.cleanup();
        let client = self.client();
        let owner =
            crate::resident_workbench::CompilerCloseOwner::ActorLifecycle(self.retained.clone());
        let owner = self.services.with_compiler_owner(owner).for_preparation();
        async move {
            let action = owner.scope(operation(client)).await;
            drop(guard);
            CompilerPreparationOutcome { action, cleanup }
        }
    }

    /// Admit synchronous preparation through the same retained cleanup owner.
    /// The recipient is borrowed by every helper; the ticket settles on unwind.
    pub fn run<T>(
        &mut self,
        action: impl FnOnce(&mut dyn FnMut(tidepool_runtime::CompilerTransactionClose)) -> T,
    ) -> CompilerPreparationOutcome<Result<T, crate::ResidentActorWorkbenchError>> {
        let mut admission = PreparationAdmissionGuard {
            owner: self.retained.clone(),
            completed: false,
        };
        let cleanup = self.cleanup();
        let owner =
            crate::resident_workbench::CompilerCloseOwner::ActorLifecycle(self.retained.clone());
        let action = self
            .services
            .with_compiler_owner(owner)
            .for_preparation()
            .run(action);
        admission.completed = true;
        drop(admission);
        CompilerPreparationOutcome { action, cleanup }
    }

    /// The runtime owns this source transaction; this preparation owner retains
    /// the existing lifecycle ticket, cancellation, and physical close evidence.
    pub fn compile_runtime_targets(
        &mut self,
        invocation: &tidepool_toolchain::artifacts::CompileInvocation<'_>,
        on_stage: impl FnMut(&str, std::time::Duration, u64),
    ) -> CompilerPreparationOutcome<
        Result<
            Result<tidepool_runtime::RuntimePreparedTargets, tidepool_runtime::RuntimeError>,
            crate::ResidentActorWorkbenchError,
        >,
    > {
        let mut admission = PreparationAdmissionGuard {
            owner: self.retained.clone(),
            completed: false,
        };
        let cleanup = self.cleanup();
        let owner =
            crate::resident_workbench::CompilerCloseOwner::ActorLifecycle(self.retained.clone());
        let action = self
            .services
            .with_compiler_owner(owner)
            .for_preparation()
            .admit_work()
            .map(|ticket| {
                let cancellation = ticket.control.cancellation.clone();
                tidepool_runtime::compile_runtime_targets_cancellable(
                    invocation,
                    cancellation,
                    on_stage,
                    move |close| ticket.consume_close(close),
                )
            });
        admission.completed = true;
        drop(admission);
        CompilerPreparationOutcome { action, cleanup }
    }

    pub fn cleanup(&self) -> CompilerPreparationCleanup {
        CompilerPreparationCleanup {
            retained: self.retained.clone(),
        }
    }

    /// The action and compiler cleanup are independent. Normal completion or
    /// dropping this future closes admission, including before its first poll.
    pub fn scope<'a, T: 'a>(
        &'a mut self,
        operation: impl std::future::Future<Output = T> + 'a,
    ) -> impl std::future::Future<Output = CompilerPreparationOutcome<T>> + 'a {
        let mut admission = PreparationAdmissionGuard {
            owner: self.retained.clone(),
            completed: false,
        };
        let cleanup = self.cleanup();
        let owner =
            crate::resident_workbench::CompilerCloseOwner::ActorLifecycle(self.retained.clone());
        async move {
            let action = self
                .services
                .with_compiler_owner(owner)
                .for_preparation()
                .scope(operation)
                .await;
            admission.completed = true;
            drop(admission);
            CompilerPreparationOutcome { action, cleanup }
        }
    }
}

impl Drop for CompilerPreparationOwner {
    fn drop(&mut self) {
        self.close();
    }
}

struct PreparationAdmissionGuard {
    owner: RetainedActorExit,
    completed: bool,
}
impl Drop for PreparationAdmissionGuard {
    fn drop(&mut self) {
        self.owner.close_compiler_admission();
        if !self.completed {
            self.owner.cancel_compiler_work();
        }
    }
}

#[must_use]
pub struct CompilerPreparationOutcome<T> {
    pub action: T,
    pub cleanup: CompilerPreparationCleanup,
}

/// Finalization uses the same retained actor receipts while active admission
/// stays closed. Dropping the guard fences and interrupts unfinished cleanup.
pub(crate) struct CompilerFinalizationGuard {
    retained: RetainedActorExit,
}

impl CompilerFinalizationGuard {
    pub(crate) fn scope<F: std::future::Future>(
        &self,
        services: &crate::capabilities::WorkbenchServices,
        operation: F,
    ) -> impl std::future::Future<Output = F::Output> {
        let owner =
            crate::resident_workbench::CompilerCloseOwner::ActorFinalization(self.retained.clone());
        let scope = services.with_compiler_owner(owner).for_cleanup();
        async move { scope.scope(operation).await }
    }
}

impl Drop for CompilerFinalizationGuard {
    fn drop(&mut self) {
        self.retained.close_compiler_finalization();
    }
}

/// Repeatable observation retaining the same receipts and native child custody.
#[derive(Clone)]
pub struct CompilerPreparationCleanup {
    retained: RetainedActorExit,
}

impl std::fmt::Debug for CompilerPreparationCleanup {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_tuple("CompilerPreparationCleanup")
            .field(&self.observation())
            .finish()
    }
}

#[must_use]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompilerPreparationCleanupObservation {
    pub admission_closed: bool,
    pub work: Vec<CompilerWorkClose>,
}

impl CompilerPreparationCleanupObservation {
    pub fn is_confirmed(&self) -> bool {
        self.admission_closed && self.work.iter().all(CompilerWorkClose::is_confirmed)
    }

    fn is_settled(&self) -> bool {
        self.admission_closed
            && !self
                .work
                .iter()
                .any(|work| matches!(work, CompilerWorkClose::Pending))
    }
}

impl CompilerPreparationCleanup {
    pub fn observation(&self) -> CompilerPreparationCleanupObservation {
        let state = self.retained.state.cleanup.lock();
        CompilerPreparationCleanupObservation {
            admission_closed: state.compiler_admission == CompilerAdmission::Closed,
            work: state
                .compilers
                .iter()
                .map(CompilerWorkRegistration::observation)
                .collect(),
        }
    }

    /// The deadline bounds observation, not native retirement. Timeout retains
    /// Pending and exact custody; it cannot manufacture confirmed cleanup.
    pub async fn wait_for_settlement(
        &self,
        timeout: std::time::Duration,
    ) -> CompilerPreparationCleanupObservation {
        let mut changed = self.retained.state.changed.subscribe();
        let waiting = async {
            loop {
                let observation = self.observation();
                if observation.is_settled() {
                    return observation;
                }
                if changed.changed().await.is_err() {
                    return self.observation();
                }
            }
        };
        match tokio::time::timeout(timeout, waiting).await {
            Ok(observation) => observation,
            Err(_) => self.observation(),
        }
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum CompilerAdmission {
    #[default]
    Active,
    Finalizing,
    Closed,
}

#[derive(Default)]
struct RetainedCleanupState {
    compiler_admission: CompilerAdmission,
    outcome: Option<crate::ResidentCleanupOutcome>,
    compilers: Vec<CompilerWorkRegistration>,
}

struct ExitState {
    lifecycle: Mutex<LifecycleState>,
    cleanup: Mutex<RetainedCleanupState>,
    requested_shutdown: Mutex<Option<ActorTerminal>>,
    acknowledged_retirement: Mutex<Option<crate::ActorRef>>,
    changed: watch::Sender<u64>,
}

/// Cloneable observation of one actor's single-assignment terminal record.
///
/// The record retains lifecycle and owned cleanup evidence, including any
/// unconfirmed compiler process custody. Cloning it creates no second root for
/// the actor's Haskell exit value. Observation is repeatable, and a waiter
/// cannot miss publication between checking and parking.
#[derive(Clone)]
pub struct RetainedActorExit {
    state: Arc<ExitState>,
}

impl std::fmt::Debug for RetainedActorExit {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_tuple("RetainedActorExit")
            .field(&self.get())
            .finish()
    }
}

impl Default for RetainedActorExit {
    fn default() -> Self {
        Self::new()
    }
}

impl RetainedActorExit {
    /// Capture the current state and attach under the publication lock. Every
    /// later transition is delivered in order until exit, detach, or rejection.
    pub fn connect_lifecycle(
        &self,
        sink: impl Fn(ActorLifecycle) -> bool + Send + Sync + 'static,
    ) -> ActorLifecycleConnection {
        let sink: Arc<LifecycleSink> = Arc::new(sink);
        let mut lifecycle = self.state.lifecycle.lock();
        let admitted = sink(lifecycle.current.clone());
        if admitted && !matches!(lifecycle.current, ActorLifecycle::Exited(_)) {
            lifecycle
                .connections
                .retain(|connection| connection.strong_count() != 0);
            lifecycle.connections.push(Arc::downgrade(&sink));
        }
        ActorLifecycleConnection { _sink: sink }
    }

    /// Terminal-only legacy/forced exits deliberately have no cleanup proof.
    pub fn cleanup(&self) -> Option<crate::ResidentCleanupOutcome> {
        let state = self.state.cleanup.lock();
        let mut outcome = state.outcome.clone()?;
        let unconfirmed: Vec<_> = state
            .compilers
            .iter()
            .map(CompilerWorkRegistration::observation)
            .filter(|close| !close.is_confirmed())
            .collect();
        if !unconfirmed.is_empty() {
            outcome.hook = crate::CleanupComponentOutcome::Unconfirmed(format!(
                "actor hook {:?}; compiler close {unconfirmed:?}",
                outcome.hook
            ));
        }
        Some(outcome)
    }

    pub(crate) fn retain_cleanup(&self, outcome: crate::ResidentCleanupOutcome) {
        self.close_cleanup_with(Some(outcome));
    }

    fn close_cleanup_with(&self, outcome: Option<crate::ResidentCleanupOutcome>) {
        let receipts = {
            let mut state = self.state.cleanup.lock();
            if let Some(outcome) = outcome {
                state.outcome.get_or_insert(outcome);
            }
            state.compiler_admission = CompilerAdmission::Closed;
            state.compilers.clone()
        };
        for receipt in receipts {
            receipt.request_cancellation();
        }
        self.notify_compiler_close();
    }

    /// Close compiler admission at terminal publication while the behavior's
    /// stopped projection still has to finish before cleanup can be issued.
    pub(crate) fn close_terminal_cleanup_admission(&self) {
        self.close_cleanup_with(None);
    }

    pub(crate) fn register_compiler_work(&self, receipt: CompilerWorkRegistration) -> bool {
        let shutdown = self.state.requested_shutdown.lock();
        let mut state = self.state.cleanup.lock();
        if state.compiler_admission != CompilerAdmission::Active
            || shutdown.is_some()
            || state.outcome.is_some()
        {
            return false;
        }
        state.compilers.push(receipt);
        true
    }

    fn close_compiler_admission(&self) {
        let mut state = self.state.cleanup.lock();
        let changed = state.compiler_admission != CompilerAdmission::Closed;
        state.compiler_admission = CompilerAdmission::Closed;
        drop(state);
        if changed {
            self.notify_compiler_close();
        }
    }

    fn cancel_compiler_work(&self) {
        let receipts = self.state.cleanup.lock().compilers.clone();
        for receipt in receipts {
            if receipt.purpose == CompilerWorkPurpose::Active {
                receipt.request_cancellation();
            }
        }
    }

    pub(crate) fn begin_compiler_finalization(
        &self,
    ) -> Result<CompilerFinalizationGuard, crate::ResidentActorWorkbenchError> {
        let mut state = self.state.cleanup.lock();
        if state.compiler_admission != CompilerAdmission::Active || state.outcome.is_some() {
            return Err(crate::ResidentActorWorkbenchError::CompilerCleanupAdmissionClosed);
        }
        state.compiler_admission = CompilerAdmission::Finalizing;
        drop(state);
        self.cancel_compiler_work();
        self.notify_compiler_close();
        Ok(CompilerFinalizationGuard {
            retained: self.clone(),
        })
    }

    pub(crate) fn register_compiler_finalization_work(
        &self,
        mut receipt: CompilerWorkRegistration,
    ) -> bool {
        let mut state = self.state.cleanup.lock();
        if state.compiler_admission != CompilerAdmission::Finalizing || state.outcome.is_some() {
            return false;
        }
        receipt.purpose = CompilerWorkPurpose::Finalization;
        state.compilers.push(receipt);
        true
    }

    fn close_compiler_finalization(&self) {
        let receipts = {
            let mut state = self.state.cleanup.lock();
            state.compiler_admission = CompilerAdmission::Closed;
            state.compilers.clone()
        };
        for receipt in receipts {
            receipt.request_cancellation();
        }
        self.notify_compiler_close();
    }

    pub(crate) fn notify_compiler_close(&self) {
        self.state.changed.send_modify(|revision| *revision += 1);
    }

    pub(crate) fn compiler_close_observations(&self) -> Vec<CompilerWorkClose> {
        self.state
            .cleanup
            .lock()
            .compilers
            .iter()
            .map(CompilerWorkRegistration::observation)
            .collect()
    }

    pub(crate) fn generation_compiler_observations(
        &self,
        dependency: &crate::resident_workbench::generation_admission::GenerationDependency,
    ) -> Vec<GenerationCompilerObservation> {
        self.state
            .cleanup
            .lock()
            .compilers
            .iter()
            .enumerate()
            .filter_map(|(registration, compiler)| {
                compiler.generation_observation(dependency, registration)
            })
            .collect()
    }

    /// Record intent without publishing an exit. Bootstrap checks this at safe
    /// boundaries; only ordinary lifecycle cleanup may publish the terminal.
    pub(crate) fn request_shutdown(&self, terminal: ActorTerminal) -> ActorTerminal {
        let terminal = terminal.bound_diagnostic();
        let terminal = self
            .state
            .requested_shutdown
            .lock()
            .get_or_insert(terminal)
            .clone();
        self.cancel_compiler_work();
        self.state.changed.send_modify(|revision| *revision += 1);
        terminal
    }

    /// Fence every selected incarnation before admission closure can wake work
    /// that settles a peer. Aliases share one lock; overlapping batches acquire
    /// their locks in the same order. Existing exits and intents remain intact.
    ///
    /// The caller must release directory and request-registry locks first. The
    /// closure may only close admissions: it must not acquire retirement locks
    /// or publish cleanup. Intent is not terminal or cleanup evidence.
    pub(crate) fn request_shutdown_batch(
        requests: &[(RetainedActorExit, ActorTerminal)],
        close_admissions: impl FnOnce(),
    ) {
        let mut owners: Vec<_> = requests.iter().collect();
        owners.sort_by_key(|(owner, _)| Arc::as_ptr(&owner.state));
        owners.dedup_by_key(|(owner, _)| Arc::as_ptr(&owner.state));
        let mut guards: Vec<_> = owners
            .iter()
            .map(|(owner, _)| owner.state.requested_shutdown.lock())
            .collect();
        for ((owner, terminal), requested) in owners.iter().zip(&mut guards) {
            if requested.is_none() && owner.get().is_none() {
                **requested = Some(terminal.clone().bound_diagnostic());
            }
        }
        close_admissions();
        drop(guards);
        for (owner, _) in owners {
            owner.cancel_compiler_work();
            owner.state.changed.send_modify(|revision| *revision += 1);
        }
    }

    pub(crate) fn requested_shutdown(&self) -> Option<ActorTerminal> {
        self.state.requested_shutdown.lock().clone()
    }

    /// Order a synchronous wake claim against this incarnation's retirement.
    /// The callback may only claim the caller's control boundary; native work
    /// starts after this lock is released.
    pub(crate) fn claim_before_shutdown<T>(
        &self,
        claim: impl FnOnce() -> T,
    ) -> Result<T, ActorTerminal> {
        let shutdown = self.state.requested_shutdown.lock();
        match shutdown.as_ref() {
            Some(terminal) => Err(terminal.clone()),
            None => Ok(claim()),
        }
    }

    /// Source settlement enters after canonical issuer/gate locks. Keep this
    /// incarnation's intent, terminal and cleanup eligibility stable through the
    /// final publication compare. The callback borrows all cleanup custody.
    pub(crate) fn with_live_source_settlement<R>(&self, settle: impl FnOnce() -> R) -> Option<R> {
        let shutdown = self.state.requested_shutdown.lock();
        let lifecycle = self.state.lifecycle.lock();
        let cleanup = self.state.cleanup.lock();
        if shutdown.is_some()
            || matches!(lifecycle.current, ActorLifecycle::Exited(_))
            || cleanup.outcome.is_some()
            || cleanup.compiler_admission != CompilerAdmission::Active
        {
            return None;
        }
        Some(settle())
    }

    pub(crate) async fn wait_requested_shutdown(&self) -> ActorTerminal {
        let mut changed = self.state.changed.subscribe();
        loop {
            if let Some(terminal) = self.requested_shutdown() {
                return terminal;
            }
            #[allow(
                clippy::expect_used,
                reason = "the corresponding watch::Sender lives in self.state \
                          alongside this receiver, so it cannot be dropped \
                          while this &self borrow is held across the await"
            )]
            changed
                .changed()
                .await
                .expect("retained actor exit owns its lifecycle sender");
        }
    }

    pub(crate) fn acknowledge_retirement(&self, supervisor: crate::ActorRef) {
        *self.state.acknowledged_retirement.lock() = Some(supervisor);
    }

    /// Whether this supervisor already received the explicit retirement result.
    pub fn retirement_acknowledged_by(&self, supervisor: crate::ActorRef) -> bool {
        *self.state.acknowledged_retirement.lock() == Some(supervisor)
    }

    #[must_use]
    pub fn new() -> Self {
        let (changed, _) = watch::channel(0);
        Self {
            state: Arc::new(ExitState {
                lifecycle: Mutex::new(LifecycleState {
                    current: ActorLifecycle::Live,
                    connections: Vec::new(),
                    result: None,
                }),
                cleanup: Mutex::new(RetainedCleanupState::default()),
                requested_shutdown: Mutex::new(None),
                acknowledged_retirement: Mutex::new(None),
                changed,
            }),
        }
    }

    /// Publish the sole terminal result.
    ///
    /// The actor lifecycle owner is the sole expected writer:
    /// `local_actor::publish_exit` is the only caller outside this module's
    /// own tests. Returning an error rather than replacing the value makes
    /// competing cleanup paths an explicit invariant violation while
    /// preserving the first result.
    pub(crate) fn publish(&self, terminal: ActorTerminal) -> Result<(), ActorExitAlreadyPublished> {
        let terminal = terminal.bound_diagnostic();
        {
            let mut retained = self.state.lifecycle.lock();
            if let ActorLifecycle::Exited(existing) = &retained.current {
                return Err(ActorExitAlreadyPublished {
                    existing: existing.clone(),
                });
            }
            if terminal.kind != ActorExitKind::Completed {
                retained.result.take();
            }
            retained.publish(ActorLifecycle::Exited(terminal));
        }
        self.state
            .changed
            .send_modify(|generation| *generation += 1);
        Ok(())
    }

    pub(crate) fn retain_result(
        &self,
        result: Arc<crate::owned_result::OwnedResultSnapshot>,
    ) -> Result<(), &'static str> {
        let mut retained = self.state.lifecycle.lock();
        if matches!(retained.current, ActorLifecycle::Exited(_)) || retained.result.is_some() {
            return Err("actor exit result was already settled");
        }
        retained.result = Some(result);
        Ok(())
    }

    pub(crate) fn result(&self) -> Option<Arc<crate::owned_result::OwnedResultSnapshot>> {
        let retained = self.state.lifecycle.lock();
        match &retained.current {
            ActorLifecycle::Exited(terminal) if terminal.kind == ActorExitKind::Completed => {
                retained.result.clone()
            }
            _ => None,
        }
    }

    /// Observe the lifecycle without waiting for an actor turn or consuming an exit.
    #[must_use]
    pub fn lifecycle(&self) -> ActorLifecycle {
        self.state.lifecycle.lock().current.clone()
    }

    /// Return the immutable result without consuming it.
    #[must_use]
    pub fn get(&self) -> Option<ActorTerminal> {
        match &self.state.lifecycle.lock().current {
            ActorLifecycle::Exited(terminal) => Some(terminal.clone()),
            _ => None,
        }
    }

    /// Wait for publication, then clone the immutable result.
    pub async fn wait(&self) -> ActorTerminal {
        let mut changed = self.state.changed.subscribe();
        loop {
            if let Some(terminal) = self.get() {
                return terminal;
            }
            // `RetainedActorExit` itself owns the sender, so closure would be
            // an internal invariant violation rather than a lifecycle case.
            if changed.changed().await.is_err() {
                unreachable!("retained actor exit signal closed while its record was live");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn root_preparation_refuses_foreign_outer_before_factory() {
        let calls = std::cell::Cell::new(0);
        let outer = tidepool_runtime::with_compiler_transaction(
            |_| {},
            || {
                let origin = tidepool_runtime::CompilerTransactionOrigin::current().unwrap();
                let failure = super::CompilerPreparationOwner::new()
                    .prepare_resident_root::<frunk::HNil, tidepool_mcp::CapturedOutput, ()>(|_| {
                        calls.set(calls.get() + 1);
                        Err(std::io::Error::other("nested factory must not run").into())
                    })
                    .err()
                    .expect("root phases cannot borrow an unsettled outer END");
                assert!(matches!(
                    failure
                        .cause
                        .downcast_ref::<tidepool_runtime::session::SourceAdmissionError>(),
                    Some(tidepool_runtime::session::SourceAdmissionError::ForeignTransaction)
                ));
                assert_eq!(
                    tidepool_runtime::CompilerTransactionOrigin::current().as_ref(),
                    Some(&origin)
                );
                assert_eq!(calls.get(), 0);
                assert!(failure.draft.is_none());
                assert!(failure.close.is_none());
                assert!(failure.cleanup().observation().work.is_empty());
            },
        );
        assert_eq!(
            outer.close,
            tidepool_runtime::CompilerTransactionClose::NotStarted
        );
        assert!(tidepool_runtime::CompilerTransactionOrigin::current().is_none());
    }

    #[test]
    fn closed_preparation_owner_cannot_issue_or_replay_root_recipe() {
        let mut owner = super::CompilerPreparationOwner::new();
        let prepared = owner.run(|_| ());
        prepared.action.unwrap();
        assert!(prepared.cleanup.observation().admission_closed);
        let calls = std::cell::Cell::new(0);
        let failure = owner
            .prepare_resident_root::<frunk::HNil, tidepool_mcp::CapturedOutput, ()>(|_| {
                calls.set(calls.get() + 1);
                Err(std::io::Error::other("factory must never run after preparation closed").into())
            })
            .err()
            .expect("closed preparation cannot issue a root");
        assert!(matches!(
            failure
                .cause
                .downcast_ref::<crate::ResidentActorWorkbenchError>(),
            Some(crate::ResidentActorWorkbenchError::CompilerCleanupAdmissionClosed)
        ));
        assert_eq!(calls.get(), 0);
        assert!(failure.draft.is_none());
        let cleanup = failure.cleanup().observation();
        assert!(cleanup.admission_closed);
        assert_eq!(
            cleanup.work,
            vec![super::CompilerWorkClose::Settled(
                tidepool_runtime::CompilerTransactionClose::NotStarted
            )]
        );
    }

    #[test]
    fn source_settlement_holds_actual_terminal_and_cleanup_eligibility() {
        let owner = super::RetainedActorExit::new();
        assert_eq!(
            owner.with_live_source_settlement(|| {
                assert!(owner.state.requested_shutdown.try_lock().is_none());
                assert!(owner.state.lifecycle.try_lock().is_none());
                assert!(owner.state.cleanup.try_lock().is_none());
                7
            }),
            Some(7)
        );
        let requested =
            super::ActorTerminal::new(super::ActorExitKind::Cancelled, "actual retirement intent");
        owner.request_shutdown(requested.clone());
        assert!(owner
            .with_live_source_settlement(|| panic!("retiring owner cannot settle source"))
            .is_none());
        assert_eq!(owner.requested_shutdown(), Some(requested));
        assert!(
            owner.get().is_none(),
            "intent is not a fabricated terminal result"
        );

        let exited = super::RetainedActorExit::new();
        exited
            .publish(super::ActorTerminal::new(
                super::ActorExitKind::Completed,
                "actual completed owner",
            ))
            .unwrap();
        assert!(exited
            .with_live_source_settlement(|| panic!("exited owner cannot settle source"))
            .is_none());
        let mut preparation = super::CompilerPreparationOwner::new();
        let client = preparation.client();
        preparation.run(|_| ()).action.unwrap();
        assert!(client
            .with_live_source_settlement(|| panic!("closed preparation cannot settle source"))
            .is_none());
    }

    fn uncertain_close() -> tidepool_runtime::CompilerTransactionClose {
        tidepool_runtime::CompilerTransactionClose::Unconfirmed(
            tidepool_extract_cmd::CompilerTransactionCloseEvidence::new(
                tidepool_extract_cmd::CompilerTransactionCloseReason::Cancelled,
                tidepool_extract_cmd::CompilerTransactionRetirement::DaemonUnobserved {
                    disconnect: None,
                },
            ),
        )
    }

    #[test]
    fn compiler_ticket_releases_only_confirmed_source_with_live_observers() {
        use crate::resident_workbench::generation_admission::{BootstrapWorld, SourceDependency};
        use tidepool_runtime::session::{ModuleEnv, ResidentSession, SessionLib};

        #[derive(Clone, Copy, Debug)]
        enum Finish {
            Confirmed,
            Unknown,
            Abandoned,
            Panic,
        }

        for finish in [
            Finish::Confirmed,
            Finish::Unknown,
            Finish::Abandoned,
            Finish::Panic,
        ] {
            let root = tempfile::tempdir().unwrap();
            let lib = SessionLib::open(
                tidepool_repr::SessionId(8112),
                root.path(),
                ModuleEnv::standalone_default(),
            )
            .unwrap();
            let mut session = ResidentSession::unbootstrapped(
                frunk::HNil,
                tidepool_mcp::CapturedOutput::new(),
                1024,
                Some(lib),
            );
            let lexical = session.mint_notebook_scope_with_lease(None).unwrap();
            let scope_id = lexical.scope();
            let weak_scope = Arc::downgrade(&lexical);
            let world = BootstrapWorld::new(None);
            world.adopt_scope(lexical.clone()).unwrap();
            let dependency = SourceDependency::World(world);
            let producer = RetainedActorExit::new();
            let observer = RetainedActorExit::new();
            let services = crate::capabilities::WorkbenchServices::new();
            let owner = services
                .with_compiler_owner(
                    crate::resident_workbench::CompilerCloseOwner::ActorLifecycle(observer.clone())
                        .shared_preparation(producer.clone()),
                )
                .with_source_dependency(&dependency);
            let ticket = owner.admit_work().unwrap();
            let control = ticket.control();
            let observation = control.observation();
            let retained_registration = observer.state.cleanup.lock().compilers[0].clone();
            drop(owner);
            drop(dependency);
            drop(lexical);
            assert!(weak_scope.upgrade().is_some());
            assert!(session.compile_view_in(scope_id).is_some());

            let expected = match finish {
                Finish::Confirmed => {
                    ticket.run(|_| ());
                    CompilerWorkClose::Settled(
                        tidepool_runtime::CompilerTransactionClose::NotStarted,
                    )
                }
                Finish::Unknown => {
                    ticket.run(|close| close(uncertain_close()));
                    CompilerWorkClose::Settled(uncertain_close())
                }
                Finish::Abandoned => {
                    drop(ticket);
                    CompilerWorkClose::Abandoned
                }
                Finish::Panic => {
                    let unwind = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        ticket.run(|_| panic!("compiler source action unwind"));
                    }));
                    assert!(unwind.is_err());
                    assert!(!matches!(
                        observation.observation(),
                        CompilerWorkClose::Pending
                    ));
                    observation.observation()
                }
            };
            assert_eq!(observation.observation(), expected);
            assert_eq!(retained_registration.observation(), expected);
            assert_eq!(
                producer.compiler_close_observations(),
                vec![expected.clone()]
            );
            assert_eq!(observer.compiler_close_observations(), vec![expected]);
            let confirmed = matches!(finish, Finish::Confirmed);
            assert_eq!(weak_scope.upgrade().is_none(), confirmed, "{finish:?}");
            session.value_handle_count();
            assert_eq!(
                session.compile_view_in(scope_id).is_none(),
                confirmed,
                "{finish:?}"
            );
            // Keep both registrations, control and read-only evidence live across
            // the scope-retirement oracle, including an explicit observed clone.
            assert_eq!(
                control.observation().observation(),
                observation.observation()
            );
            assert_eq!(
                retained_registration.observer().observation(),
                observation.observation()
            );
        }
    }

    #[test]
    fn compiler_partial_admission_refusal_releases_not_started_source() {
        use crate::resident_workbench::generation_admission::{BootstrapWorld, SourceDependency};

        let mut session = tidepool_runtime::session::PersistentSession::new(None, 1024);
        let lexical = session.mint_notebook_scope_with_lease(None).unwrap();
        let weak_scope = Arc::downgrade(&lexical);
        let world = BootstrapWorld::new(None);
        world.adopt_scope(lexical.clone()).unwrap();
        let dependency = SourceDependency::World(world);
        let producer = RetainedActorExit::new();
        let observer = RetainedActorExit::new();
        observer.close_terminal_cleanup_admission();
        let services = crate::capabilities::WorkbenchServices::new();
        let owner = services
            .with_compiler_owner(
                crate::resident_workbench::CompilerCloseOwner::ActorLifecycle(observer.clone())
                    .shared_preparation(producer.clone()),
            )
            .with_source_dependency(&dependency);
        assert!(matches!(
            owner.admit_work(),
            Err(crate::ResidentActorWorkbenchError::CompilerCleanupAdmissionClosed)
        ));
        drop(owner);
        drop(dependency);
        drop(lexical);
        assert!(weak_scope.upgrade().is_none());
        assert_eq!(
            producer.compiler_close_observations(),
            vec![CompilerWorkClose::Settled(
                tidepool_runtime::CompilerTransactionClose::NotStarted
            )]
        );
        assert!(observer.compiler_close_observations().is_empty());
    }

    #[test]
    fn compiler_original_binding_preserves_identity_until_confirmed_close() {
        let mut session = tidepool_runtime::session::PersistentSession::new(None, 1024);
        let selected = session.mint_notebook_scope_with_lease(None).unwrap();
        let foreign = session.mint_notebook_scope_with_lease(None).unwrap();
        let original = selected.original_source().clone();
        let weak_original = Arc::downgrade(&original);
        let owner = RetainedActorExit::new();
        let services = crate::capabilities::WorkbenchServices::new();
        let ticket = admitted_compiler(&services, &owner);
        let observation = ticket.control().observation();
        ticket.bind_original_source(original.clone()).unwrap();
        ticket.bind_original_source(original.clone()).unwrap();
        assert!(matches!(
            ticket.bind_original_source(foreign.original_source().clone()),
            Err(ExecutionSourceBindingError::DifferentSource)
        ));
        assert!(matches!(
            &*observation.state.lock(),
            CompilerWorkState::Retained { source, .. }
                if matches!(source.get(), Some(ExecutionSourceOrigin::Original(retained)) if Arc::ptr_eq(retained, &original))
        ));
        drop(original);
        drop(selected);
        assert!(weak_original.upgrade().is_some());
        ticket.run(|_| ());
        assert!(weak_original.upgrade().is_none());
        assert_eq!(
            observation.observation(),
            CompilerWorkClose::Settled(tidepool_runtime::CompilerTransactionClose::NotStarted)
        );
        assert_eq!(
            owner.compiler_close_observations(),
            vec![observation.observation()]
        );
    }

    #[tokio::test]
    async fn compiler_ticket_unknown_close_keeps_source_fence_unconfirmed() {
        let services = crate::capabilities::WorkbenchServices::new();
        let retained = super::RetainedActorExit::new();
        let world = crate::resident_workbench::generation_admission::BootstrapWorld::new(None);
        let dependency =
            crate::resident_workbench::generation_admission::SourceDependency::World(world);
        let scope = services
            .with_compiler_owner(
                crate::resident_workbench::CompilerCloseOwner::ActorLifecycle(retained),
            )
            .with_source_dependency(&dependency);
        let ticket = scope.admit_work().unwrap();
        ticket.run(|close| close(uncertain_close()));
        assert!(scope.admit_work().is_err());
        assert!(dependency.with_open_admission(|| ()).is_err());
    }

    #[test]
    fn synchronous_preparation_retains_callback_uncertainty_and_primary_action() {
        let mut owner = super::CompilerPreparationOwner::new();
        let expected = uncertain_close();
        let outcome = owner.run(|settlement| {
            settlement(expected.clone());
            Err::<(), _>("primary source refusal")
        });
        assert_eq!(outcome.action.unwrap(), Err("primary source refusal"));
        assert!(outcome.cleanup.observation().admission_closed);
        assert!(!outcome.cleanup.observation().is_confirmed());
        assert_eq!(
            outcome.cleanup.observation().work,
            vec![super::CompilerWorkClose::Settled(expected)]
        );
    }

    #[test]
    fn callback_uncertainty_survives_preparation_unwind() {
        let mut owner = super::CompilerPreparationOwner::new();
        let cleanup = owner.cleanup();
        let expected = uncertain_close();
        let unwind = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            owner.run(|settlement| {
                settlement(expected.clone());
                panic!("primary action unwind");
            });
        }));
        assert!(unwind.is_err());
        assert!(cleanup.observation().admission_closed);
        assert!(!cleanup.observation().is_confirmed());
        assert_eq!(
            cleanup.observation().work,
            vec![super::CompilerWorkClose::Settled(expected)]
        );
    }

    #[test]
    fn public_compiler_owner_refuses_absent_lifecycle_authority() {
        assert!(matches!(
            super::ActorCompilerCloseOwner::current(),
            Err(crate::ResidentActorWorkbenchError::CompilerCleanupOwnerUnavailable)
        ));
    }

    #[test]
    fn unpolled_shared_client_scope_closes_its_admission() {
        let mut owner = CompilerPreparationOwner::new();
        let cleanup = owner.cleanup();
        let operation = owner.scope_with_client(|_| std::future::pending::<()>());
        assert!(!cleanup.observation().is_confirmed());
        drop(operation);
        assert!(cleanup.observation().is_confirmed());
        assert!(owner.client().claim(|| ()).is_err());
    }

    #[tokio::test]
    async fn public_compiler_owner_retains_current_receipt_and_independent_action() {
        let mut owner = super::CompilerPreparationOwner::new();
        let expected = uncertain_close();
        let outcome = owner
            .scope(async {
                let authority = super::ActorCompilerCloseOwner::current().unwrap();
                let result = authority
                    .run(|settlement| {
                        settlement(expected.clone());
                        42
                    })
                    .unwrap();
                assert_eq!(result.action, 42);
                assert_eq!(result.close, expected);
            })
            .await;
        assert_eq!(
            outcome.cleanup.observation().work,
            vec![super::CompilerWorkClose::Settled(expected)]
        );
        assert!(!outcome.cleanup.observation().is_confirmed());
    }

    #[test]
    fn fresh_source_failure_closes_preparation_and_fresh_owner_can_compile() {
        let mut failed = super::CompilerPreparationOwner::new();
        let refusal = failed.run(|settlement| {
            tidepool_runtime::compile_haskell(
                "module ReceiptFailure where\nvalue =\n",
                "value",
                &[],
                settlement,
            )
        });
        assert!(matches!(
            refusal.action.unwrap(),
            Err(tidepool_runtime::CompileError::Diagnostics(_))
        ));
        assert!(refusal.cleanup.observation().is_confirmed());
        assert_eq!(
            refusal.cleanup.observation().work,
            vec![super::CompilerWorkClose::Settled(
                tidepool_runtime::CompilerTransactionClose::Clean
            )]
        );
        let mut fresh = super::CompilerPreparationOwner::new();
        let accepted = fresh.run(|settlement| {
            tidepool_runtime::compile_haskell(
                "module ReceiptSuccess where\nvalue = (42 :: Int)\n",
                "value",
                &[],
                settlement,
            )
        });
        assert!(accepted.action.unwrap().is_ok());
        assert!(accepted.cleanup.observation().is_confirmed());
        assert_eq!(
            accepted.cleanup.observation().work,
            vec![super::CompilerWorkClose::Settled(
                tidepool_runtime::CompilerTransactionClose::Clean
            )]
        );
    }

    #[tokio::test]
    async fn source_preparation_scope_preserves_action_and_confirms_no_native_work() {
        let mut owner = super::CompilerPreparationOwner::new();
        assert!(!owner.cleanup().observation().is_confirmed());
        let outcome = owner.scope(async { Ok::<_, &str>(42) }).await;
        assert_eq!(outcome.action, Ok(42));
        assert!(outcome.cleanup.observation().is_confirmed());
        assert!(outcome.cleanup.observation().work.is_empty());
    }

    async fn abandoned_source_action<T>(action: T) -> super::CompilerPreparationOutcome<T> {
        let mut owner = super::CompilerPreparationOwner::new();
        owner
            .scope(async move {
                let ticket = crate::capabilities::CompilerOwnerScope::current()
                    .unwrap()
                    .admit_work()
                    .unwrap();
                drop(ticket);
                action
            })
            .await
    }

    #[tokio::test]
    async fn source_preparation_success_survives_abandoned_compiler_obligation() {
        let outcome = abandoned_source_action(Ok::<_, &str>(42)).await;
        assert_eq!(outcome.action, Ok(42));
        assert!(!outcome.cleanup.observation().is_confirmed());
        assert_eq!(
            outcome.cleanup.observation().work,
            vec![super::CompilerWorkClose::Abandoned]
        );
    }

    #[tokio::test]
    async fn source_preparation_primary_failure_survives_abandoned_compiler_obligation() {
        let outcome = abandoned_source_action(Err::<(), _>("primary source refusal")).await;
        assert_eq!(outcome.action, Err("primary source refusal"));
        assert!(!outcome.cleanup.observation().is_confirmed());
        assert_eq!(
            outcome.cleanup.observation().work,
            vec![super::CompilerWorkClose::Abandoned]
        );
    }

    #[test]
    fn dropping_unpolled_source_scope_closes_admission_without_fabricated_actor() {
        let services = crate::capabilities::WorkbenchServices::new();
        let mut owner = super::CompilerPreparationOwner::new();
        let captured = services
            .with_compiler_owner(
                crate::resident_workbench::CompilerCloseOwner::ActorLifecycle(
                    owner.retained.clone(),
                ),
            )
            .for_preparation();
        let observation = owner.cleanup();
        let operation = owner.scope(async {
            panic!("unpolled action cannot execute");
        });
        drop(operation);
        assert!(observation.observation().is_confirmed());
        assert!(captured.admit_work().is_err());
        assert!(owner.retained.get().is_none());
        assert!(owner.retained.cleanup().is_none());
    }

    #[tokio::test]
    async fn cancelled_source_scope_retains_abandonment_and_closes_late_admission() {
        let services = crate::capabilities::WorkbenchServices::new();
        let mut owner = super::CompilerPreparationOwner::new();
        let captured = services
            .with_compiler_owner(
                crate::resident_workbench::CompilerCloseOwner::ActorLifecycle(
                    owner.retained.clone(),
                ),
            )
            .for_preparation();
        let observation = owner.cleanup();
        let mut operation = Box::pin(owner.scope(async {
            let _ticket = crate::capabilities::CompilerOwnerScope::current()
                .unwrap()
                .admit_work()
                .unwrap();
            std::future::pending::<()>().await;
        }));
        std::future::poll_fn(|context| {
            assert!(std::future::Future::poll(operation.as_mut(), context).is_pending());
            std::task::Poll::Ready(())
        })
        .await;
        assert_eq!(
            observation.observation().work,
            vec![super::CompilerWorkClose::Pending]
        );
        drop(operation);
        assert!(observation.observation().admission_closed);
        assert_eq!(
            observation.observation().work,
            vec![super::CompilerWorkClose::Abandoned]
        );
        assert!(!observation.observation().is_confirmed());
        assert!(captured.admit_work().is_err());
    }

    #[tokio::test]
    async fn source_cleanup_deadline_retains_pending_until_actual_late_scope_finish() {
        let mut owner = super::CompilerPreparationOwner::new();
        let (release, proceed) = std::sync::mpsc::channel();
        let outcome = owner
            .scope(async {
                let ticket = crate::capabilities::CompilerOwnerScope::current()
                    .unwrap()
                    .admit_work()
                    .unwrap();
                let _native = tidepool_runtime::spawn_blocking_in_span(move || {
                    ticket.run_for_workload(
                        tidepool_toolchain::artifacts::CompileWorkload::Preparation,
                        |_settlement| {
                            proceed
                                .recv_timeout(std::time::Duration::from_secs(5))
                                .unwrap()
                        },
                    );
                });
                42
            })
            .await;
        assert_eq!(outcome.action, 42);
        let pending = outcome
            .cleanup
            .wait_for_settlement(std::time::Duration::ZERO)
            .await;
        assert!(pending.admission_closed);
        assert_eq!(pending.work, vec![super::CompilerWorkClose::Pending]);
        assert!(!pending.is_confirmed());
        release.send(()).unwrap();
        let settled = outcome
            .cleanup
            .wait_for_settlement(std::time::Duration::from_secs(5))
            .await;
        assert!(settled.is_confirmed());
        assert_eq!(
            settled.work,
            vec![super::CompilerWorkClose::Settled(
                tidepool_runtime::CompilerTransactionClose::NotStarted
            )]
        );
    }

    use std::time::Duration;

    use super::*;

    fn clean_actor_cleanup(actor: crate::ActorRef) -> crate::ResidentCleanupOutcome {
        crate::ResidentCleanupOutcome {
            actor,
            hook: crate::CleanupComponentOutcome::Confirmed,
            realm: crate::CleanupComponentOutcome::Confirmed,
            children: crate::CleanupComponentOutcome::Confirmed,
        }
    }

    fn admitted_compiler(
        services: &crate::capabilities::WorkbenchServices,
        owner: &RetainedActorExit,
    ) -> CompilerWorkTicket {
        services
            .with_compiler_owner(
                crate::resident_workbench::CompilerCloseOwner::ActorLifecycle(owner.clone()),
            )
            .for_preparation()
            .admit_work()
            .unwrap()
    }

    #[tokio::test]
    async fn inspection_ticket_keeps_residency_until_cancelled_or_unused_close_publication() {
        use crate::resident_workbench::generation_admission::{BootstrapWorld, SourceDependency};
        use tidepool_runtime::session::{
            GenerationArtifactReference, ModuleEnv, ResidentSession, SessionLib,
            WorldInspectionError,
        };

        for unused in [false, true] {
            let root = tempfile::tempdir().unwrap();
            let lib = SessionLib::open(
                tidepool_repr::SessionId(8101),
                root.path(),
                ModuleEnv::standalone_default(),
            )
            .unwrap();
            let mut session = ResidentSession::unbootstrapped(
                frunk::HNil,
                tidepool_mcp::CapturedOutput::new(),
                1024,
                Some(lib),
            );
            let scope = session.mint_notebook_scope_with_lease(None).unwrap();
            let original = scope.original_source().clone();
            let world = BootstrapWorld::new(None);
            world.adopt_scope(scope.clone()).unwrap();
            let dependency = SourceDependency::World(world);
            let reference =
                GenerationArtifactReference::capture(b"inspection close control".to_vec());
            let admitted = session
                .capture_inspection_world_in(scope.scope(), &reference, &original)
                .unwrap();
            assert_eq!(session.outstanding_custody(), 1);
            let services = crate::capabilities::WorkbenchServices::new();
            let owner = RetainedActorExit::new();
            let ticket = admitted_compiler(&services, &owner);
            let ticket = if unused {
                ticket.with_source_claim(dependency.claim_actor_world().unwrap())
            } else {
                ticket
            };
            let ticket = ticket.for_resident_work(admitted);
            let observation = ticket.control().observation();
            assert_eq!(session.outstanding_custody(), 2);

            let (notified, notifications) = std::sync::mpsc::channel();
            let (resume_drop, dropped) = std::sync::mpsc::channel();
            let dropped = Mutex::new(dropped);
            let observe_original = original.clone();
            let observe_dependency = dependency.clone();
            session.set_custody_cleanup_notifier(Arc::new(move || {
                notified
                    .send((
                        observation.observation(),
                        observe_original.with_open_source_admission(|| ()).is_ok(),
                        observe_dependency.claim_actor_world().is_ok(),
                    ))
                    .unwrap();
                dropped
                    .lock()
                    .recv_timeout(Duration::from_secs(10))
                    .unwrap();
            }));

            let (entered, entering) = std::sync::mpsc::channel();
            let (continue_action, continued) = std::sync::mpsc::channel();
            let (finished, finishing) = std::sync::mpsc::channel();
            let worker = tidepool_runtime::spawn_blocking_in_span(move || {
                if unused {
                    drop(ticket);
                } else {
                    let settled = ticket
                        .run_source_compiler_phase(
                            &dependency,
                            tidepool_toolchain::artifacts::CompileWorkload::Foreground,
                            |source_owner, admitted, report| {
                                let result = tidepool_runtime::session::run_admitted_compiler_world(
                                    source_owner,
                                    admitted,
                                    || {
                                        entered.send(()).unwrap();
                                        continued.recv_timeout(Duration::from_secs(10)).unwrap();
                                        Err(WorldInspectionError::UnsupportedSource)
                                    },
                                );
                                // Exercise the real source owner's uncertain END path;
                                // this control does not claim a physical compiler request.
                                report(uncertain_close());
                                result
                            },
                        )
                        .unwrap();
                    assert!(!settled.close().resources_retired());
                }
                finished.send(()).unwrap();
            });
            if !unused {
                entering.recv_timeout(Duration::from_secs(10)).unwrap();
                owner.request_shutdown(ActorTerminal::new(
                    ActorExitKind::Cancelled,
                    "inspection waiter lost",
                ));
                // A lost async waiter does not destroy the blocking compiler owner.
                drop(worker);
                assert_eq!(session.outstanding_custody(), 3);
                continue_action.send(()).unwrap();
            } else {
                drop(worker);
            }

            let (close, source_open, actor_open) =
                notifications.recv_timeout(Duration::from_secs(10)).unwrap();
            assert_eq!(close, CompilerWorkClose::Pending);
            assert!(source_open && actor_open);
            assert_eq!(
                session.outstanding_custody(),
                if unused { 1 } else { 2 },
                "ticket and transaction outlive consumed carrier"
            );
            resume_drop.send(()).unwrap();

            let (close, source_open, actor_open) =
                notifications.recv_timeout(Duration::from_secs(10)).unwrap();
            if unused {
                assert_eq!(close, CompilerWorkClose::Abandoned);
                assert!(
                    source_open,
                    "unused work never entered a source transaction"
                );
            } else {
                assert!(
                    matches!(close, CompilerWorkClose::Settled(ref close) if !close.resources_retired())
                );
                assert!(
                    !source_open,
                    "source uncertainty precedes final work release"
                );
            }
            assert!(
                !actor_open,
                "ticket claim uncertainty precedes final work release"
            );
            assert_eq!(session.outstanding_custody(), usize::from(!unused));
            resume_drop.send(()).unwrap();
            if !unused {
                let (close, source_open, actor_open) =
                    notifications.recv_timeout(Duration::from_secs(10)).unwrap();
                assert!(
                    matches!(close, CompilerWorkClose::Settled(ref close) if !close.resources_retired())
                );
                assert!(!source_open && !actor_open);
                assert_eq!(
                    session.outstanding_custody(),
                    0,
                    "transaction context drops before its final work guard"
                );
                resume_drop.send(()).unwrap();
            }
            finishing.recv_timeout(Duration::from_secs(10)).unwrap();
        }
    }

    #[test]
    fn nested_shared_registrations_stop_only_the_actual_producer() {
        let services = crate::capabilities::WorkbenchServices::new();
        for stop in 0..3 {
            let producer = RetainedActorExit::new();
            let intermediate = RetainedActorExit::new();
            let observer = RetainedActorExit::new();
            let owner = services
                .with_compiler_owner(
                    crate::resident_workbench::CompilerCloseOwner::ActorLifecycle(observer.clone()),
                )
                .for_preparation()
                .shared_preparation(intermediate.clone())
                .shared_preparation(producer.clone());
            let ticket = owner.admit_work().unwrap();
            let observation = ticket.control().observation();
            for recipient in [&producer, &intermediate, &observer] {
                assert_eq!(
                    recipient.compiler_close_observations(),
                    vec![CompilerWorkClose::Pending]
                );
            }
            [&observer, &intermediate, &producer][stop].request_shutdown(ActorTerminal::new(
                ActorExitKind::Cancelled,
                "one recipient stopped",
            ));
            let action = ticket.run(|_| tidepool_extract_cmd::compiler_host_checkpoint());
            if stop == 2 {
                assert_eq!(action.unwrap_err().kind(), std::io::ErrorKind::Interrupted);
            } else {
                action.unwrap();
            }
            assert_eq!(
                observation.observation(),
                CompilerWorkClose::Settled(tidepool_runtime::CompilerTransactionClose::NotStarted)
            );
            for recipient in [&producer, &intermediate, &observer] {
                assert_eq!(
                    recipient.compiler_close_observations(),
                    vec![observation.observation()]
                );
            }
        }
    }

    #[test]
    fn shared_finalization_purpose_is_recipient_local_and_observation_only() {
        let services = crate::capabilities::WorkbenchServices::new();
        let producer = RetainedActorExit::new();
        let observer = RetainedActorExit::new();
        let guard = observer.begin_compiler_finalization().unwrap();
        let owner = services
            .with_compiler_owner(
                crate::resident_workbench::CompilerCloseOwner::ActorFinalization(observer.clone()),
            )
            .for_preparation()
            .shared_preparation(producer.clone());
        let ticket = owner.admit_work().unwrap();
        {
            let producer_state = producer.state.cleanup.lock();
            let observer_state = observer.state.cleanup.lock();
            assert_eq!(
                producer_state.compilers[0].purpose,
                CompilerWorkPurpose::Active
            );
            assert_eq!(
                observer_state.compilers[0].purpose,
                CompilerWorkPurpose::Finalization
            );
            assert!(matches!(
                producer_state.compilers[0].access,
                CompilerWorkAccess::Controlled(_)
            ));
            assert!(matches!(
                observer_state.compilers[0].access,
                CompilerWorkAccess::Observed(_)
            ));
        }
        drop(guard);
        ticket
            .run(|_| tidepool_extract_cmd::compiler_host_checkpoint())
            .unwrap();
        assert_eq!(
            producer.compiler_close_observations(),
            observer.compiler_close_observations()
        );
    }

    #[tokio::test]
    async fn actor_exit_cancels_host_admission_after_compiler_close() {
        let services = crate::capabilities::WorkbenchServices::new();
        let owner = RetainedActorExit::new();
        let ticket = admitted_compiler(&services, &owner);
        let outcome = ticket.run_with_close(|_| 17);
        let host = outcome.host_admission_cancellation().unwrap();
        assert_eq!(*outcome.action(), 17);
        assert_eq!(
            *outcome.close(),
            tidepool_runtime::CompilerTransactionClose::NotStarted
        );
        host.checkpoint().unwrap();
        owner.request_shutdown(ActorTerminal::new(ActorExitKind::Cancelled, "stop sealing"));
        assert_eq!(
            host.checkpoint().unwrap_err().kind(),
            std::io::ErrorKind::Interrupted
        );
        assert_eq!(
            owner.compiler_close_observations(),
            vec![CompilerWorkClose::Settled(
                tidepool_runtime::CompilerTransactionClose::NotStarted
            )]
        );
    }

    #[tokio::test]
    async fn finalization_histories_keep_active_and_captured_admission_closed() {
        let services = crate::capabilities::WorkbenchServices::new();
        for kind in [
            ActorExitKind::Completed,
            ActorExitKind::Failed,
            ActorExitKind::Cancelled,
            ActorExitKind::Interrupted,
        ] {
            for retain_first in [false, true] {
                let retained = RetainedActorExit::new();
                let active = services
                    .with_compiler_owner(
                        crate::resident_workbench::CompilerCloseOwner::ActorLifecycle(
                            retained.clone(),
                        ),
                    )
                    .for_preparation();
                active.admit_work().unwrap().run(|_| ());
                retained.request_shutdown(ActorTerminal::new(kind, "stop active work"));
                assert!(active.admit_work().is_err());
                let guard = retained.begin_compiler_finalization().unwrap();
                assert!(retained.begin_compiler_finalization().is_err());
                let finalizer = guard
                    .scope(&services, async {
                        crate::ActorCompilerCloseOwner::current().unwrap()
                    })
                    .await;
                finalizer
                    .run(|close| close(tidepool_runtime::CompilerTransactionClose::Clean))
                    .unwrap();
                assert!(
                    active.admit_work().is_err(),
                    "finalization must not reopen active work"
                );
                let pending = guard
                    .scope(&services, async {
                        crate::capabilities::CompilerOwnerScope::current()
                            .unwrap()
                            .admit_work()
                            .unwrap()
                    })
                    .await;
                let actor = crate::ActorRef::first(crate::ActorId(331));
                if retain_first {
                    retained.retain_cleanup(clean_actor_cleanup(actor));
                    drop(guard);
                } else {
                    drop(guard);
                    retained.retain_cleanup(clean_actor_cleanup(actor));
                }
                assert!(matches!(
                    retained.cleanup().unwrap().hook,
                    crate::CleanupComponentOutcome::Unconfirmed(_)
                ));
                let mut entered = false;
                assert!(matches!(
                    finalizer.run(|_| entered = true),
                    Err(crate::ResidentActorWorkbenchError::CompilerCleanupAdmissionClosed)
                ));
                assert!(!entered);
                assert!(active.admit_work().is_err());
                pending.run(|_| ());
                assert!(retained.cleanup().unwrap().is_confirmed());
                let state = retained.state.cleanup.lock();
                assert!(state.compiler_admission == CompilerAdmission::Closed);
                assert!(state.outcome.is_some());
            }
        }
    }

    #[test]
    fn retaining_cleanup_without_stop_interrupts_admitted_active_compiler() {
        let services = crate::capabilities::WorkbenchServices::new();
        let retained = RetainedActorExit::new();
        let ticket = admitted_compiler(&services, &retained);
        let actor = crate::ActorRef::first(crate::ActorId(332));
        retained.retain_cleanup(clean_actor_cleanup(actor));
        assert!(retained.requested_shutdown().is_none());
        assert!(admitted_compiler_refusal(&services, &retained));
        assert!(retained.begin_compiler_finalization().is_err());
        let directory = tempfile::tempdir().unwrap();
        let missing = directory.path().join("must-not-be-read");
        let result = ticket.run(|_close| tidepool_toolchain::cache::source_root_manifest(&missing));
        assert_eq!(
            result.unwrap_err().source.kind(),
            std::io::ErrorKind::Interrupted
        );
        assert!(retained.cleanup().unwrap().is_confirmed());
    }

    fn admitted_compiler_refusal(
        services: &crate::capabilities::WorkbenchServices,
        retained: &RetainedActorExit,
    ) -> bool {
        services
            .with_compiler_owner(
                crate::resident_workbench::CompilerCloseOwner::ActorLifecycle(retained.clone()),
            )
            .for_preparation()
            .admit_work()
            .is_err()
    }

    #[tokio::test]
    async fn finalization_timeout_retains_pending_until_native_late_close() {
        let services = crate::capabilities::WorkbenchServices::new();
        let retained = RetainedActorExit::new();
        let terminal = ActorTerminal::new(ActorExitKind::Cancelled, "stop before hook");
        retained.request_shutdown(terminal.clone());
        let guard = retained.begin_compiler_finalization().unwrap();
        let finalizer = guard
            .scope(&services, async {
                crate::ActorCompilerCloseOwner::current().unwrap()
            })
            .await;
        let (entered, observed) = tokio::sync::oneshot::channel();
        let (release, proceed) = std::sync::mpsc::channel();
        let directory = tempfile::tempdir().unwrap();
        let missing = directory.path().join("must-not-be-read");
        let native_owner = finalizer.clone();
        let native = tokio::task::spawn_blocking(move || {
            native_owner.run(|_close| {
                entered.send(()).unwrap();
                proceed.recv_timeout(Duration::from_secs(5)).unwrap();
                tidepool_toolchain::cache::source_root_manifest(&missing)
            })
        });
        tokio::time::timeout(Duration::from_secs(5), observed)
            .await
            .unwrap()
            .unwrap();
        retained.request_shutdown(terminal);
        finalizer
            .run(|close| close(tidepool_runtime::CompilerTransactionClose::Clean))
            .unwrap();
        let observation = CompilerPreparationCleanup {
            retained: retained.clone(),
        }
        .wait_for_settlement(Duration::from_millis(1))
        .await;
        assert!(!observation.is_confirmed());
        assert!(observation
            .work
            .iter()
            .any(|work| matches!(work, CompilerWorkClose::Pending)));
        drop(guard);
        retained.retain_cleanup(clean_actor_cleanup(crate::ActorRef::first(crate::ActorId(
            333,
        ))));
        assert!(matches!(
            retained.cleanup().unwrap().hook,
            crate::CleanupComponentOutcome::Unconfirmed(_)
        ));
        let mut entered_late = false;
        assert!(finalizer.run(|_| entered_late = true).is_err());
        assert!(!entered_late);
        release.send(()).unwrap();
        let outcome = tokio::time::timeout(Duration::from_secs(5), native)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(
            outcome.action.as_ref().unwrap_err().source.kind(),
            std::io::ErrorKind::Interrupted
        );
        assert!(matches!(
            outcome.close,
            tidepool_runtime::CompilerTransactionClose::NotStarted
        ));
        assert!(retained.cleanup().unwrap().is_confirmed());
    }

    #[tokio::test]
    async fn finalization_preserves_primary_failure_and_uncertainty_on_unwind() {
        let services = crate::capabilities::WorkbenchServices::new();
        for unwind in [false, true] {
            let retained = RetainedActorExit::new();
            retained.request_shutdown(ActorTerminal::new(
                ActorExitKind::Failed,
                "original actor failure",
            ));
            let expected = uncertain_close();
            let operation = std::panic::AssertUnwindSafe(async {
                let guard = retained.begin_compiler_finalization().unwrap();
                guard
                    .scope(&services, async {
                        let result = crate::ActorCompilerCloseOwner::current()
                            .unwrap()
                            .run(|close| {
                                close(expected.clone());
                                if unwind {
                                    panic!("primary hook unwind");
                                }
                                Err::<(), _>("primary hook failure")
                            })
                            .unwrap();
                        assert_eq!(result.action, Err("primary hook failure"));
                        assert_eq!(result.close, expected);
                    })
                    .await;
            });
            let result = futures_util::FutureExt::catch_unwind(operation).await;
            assert_eq!(result.is_err(), unwind);
            assert!(retained.begin_compiler_finalization().is_err());
            retained.retain_cleanup(clean_actor_cleanup(crate::ActorRef::first(crate::ActorId(
                334,
            ))));
            assert_eq!(
                retained.compiler_close_observations(),
                vec![CompilerWorkClose::Settled(expected)]
            );
            assert!(matches!(
                retained.cleanup().unwrap().hook,
                crate::CleanupComponentOutcome::Unconfirmed(_)
            ));
            assert_eq!(
                retained.requested_shutdown().unwrap().kind,
                ActorExitKind::Failed
            );
        }
    }

    #[test]
    fn pending_compiler_prevents_confirmed_actor_stop_until_actual_late_close() {
        let services = crate::capabilities::WorkbenchServices::new();
        let owner = RetainedActorExit::new();
        let ticket = admitted_compiler(&services, &owner);
        let actor = crate::ActorRef::first(crate::ActorId(1));
        owner.retain_cleanup(clean_actor_cleanup(actor));
        owner
            .publish(completed("actor stopped while compiler was pending"))
            .unwrap();
        assert!(!owner.cleanup().unwrap().is_confirmed());
        assert_eq!(
            owner.compiler_close_observations(),
            vec![CompilerWorkClose::Pending]
        );
        // The blocking owner survives the vanished async waiter and settles its
        // affine obligation independently of the actor's immutable terminal.
        assert_eq!(
            ticket.run(|close| {
                close(tidepool_runtime::CompilerTransactionClose::Clean);
                Ok::<_, &'static str>(42)
            }),
            Ok(42)
        );
        assert!(owner.cleanup().unwrap().is_confirmed());
        assert_eq!(
            owner.get(),
            Some(completed("actor stopped while compiler was pending"))
        );
        assert!(services
            .with_compiler_owner(
                crate::resident_workbench::CompilerCloseOwner::ActorLifecycle(owner.clone())
            )
            .for_preparation()
            .admit_work()
            .is_err());
    }

    #[test]
    fn issued_daemon_retirement_settles_actor_resources_without_authorizing_failed_cells() {
        // The owning native runner must provide its actual private daemon;
        // direct fallback cannot issue the daemon retirement under test.
        std::env::var_os(tidepool_extract_cmd::REQUIRED_DAEMON_ENDPOINT_ENV)
            .expect("this regression requires the native runner's owned compiler daemon");
        let services = crate::capabilities::WorkbenchServices::new();
        let owner = RetainedActorExit::new();
        let ticket = admitted_compiler(&services, &owner);
        let observation = ticket.control().observation();
        let terminal = ActorTerminal::new(ActorExitKind::Cancelled, "cancel accepted compiler use");
        let settled = ticket.run_with_close(|close| {
            tidepool_toolchain::artifacts::check_source(
                &tidepool_toolchain::artifacts::SourceCheckRequest {
                    source: "module RetirementObservation where\nvalue = (42 :: Int)\n",
                    include: &[], fallback_module_name: "RetirementObservation",
                }, close,
            ).expect("the real compiler request must finish before cancellation of its still-open transaction");
            assert!(matches!(observation.observation(), CompilerWorkClose::Pending));
            owner.request_shutdown(terminal.clone());
            Err::<(), _>("primary cancelled action")
        });
        assert_eq!(settled.action(), &Err("primary cancelled action"));
        let issued = settled.close().clone();
        assert!(matches!(
            &issued,
            tidepool_runtime::CompilerTransactionClose::Retired(_)
        ));
        assert!(issued.resources_retired());
        assert!(
            !issued.is_clean(),
            "abnormal resource settlement cannot authorize compiler publication"
        );
        let tidepool_runtime::CompilerTransactionClose::Retired(evidence) = &issued else {
            unreachable!()
        };
        let failure = tidepool_toolchain::failclass::classify_compile(
            &tidepool_toolchain::CompileError::CompilerPreparationRetired(Box::new(
                evidence.clone(),
            )),
        );
        assert_eq!(
            failure.cause,
            Some(tidepool_toolchain::failclass::CompileFailureCause::CompilerActionRetired)
        );
        let encoded = serde_json::to_value(&failure.cause).unwrap();
        assert_eq!(encoded["kind"], "compiler_action_retired");
        assert_eq!(
            serde_json::from_value::<Option<tidepool_toolchain::failclass::CompileFailureCause>>(
                encoded
            )
            .unwrap(),
            failure.cause
        );
        owner.retain_cleanup(clean_actor_cleanup(crate::ActorRef::first(crate::ActorId(
            334,
        ))));
        owner.publish(terminal.clone()).unwrap();
        assert_eq!(owner.get(), Some(terminal));
        assert!(owner.cleanup().unwrap().is_confirmed());
        assert!(admitted_compiler_refusal(&services, &owner));

        let actor = crate::ActorRef::first(crate::ActorId(335));
        let execution = tidepool_runtime::session::WorkbenchExecutionId::from_digest([33; 16]);
        let failed = Err(crate::KernelInvocationFailure::Failed {
            actor,
            detail: "primary execution failure".into(),
            receipts: Vec::new(),
            diagnostic: None,
        });
        let cancelled = Err(crate::KernelInvocationFailure::Cancelled { actor });
        let complete = Ok(crate::KernelStep::Continue(
            tidepool_runtime::session::WorkbenchResponse {
                publication: None,
                status: tidepool_runtime::session::WorkbenchRunStatus::Completed,
                summary: None,
                items: Vec::new(),
                next_index: 1,
                total: 1,
            },
        ));
        for (reply, expected) in [
            (&failed, crate::CellExitCause::Failed),
            (&cancelled, crate::CellExitCause::Cancelled),
        ] {
            let exit = crate::CellExit::from_reply(
                execution.clone(),
                reply,
                owner.cleanup().unwrap().is_confirmed(),
                false,
            );
            assert_eq!(exit.cause, expected);
            assert!(exit.cleanup_confirmed);
            assert!(!exit.permits_context_commit());
        }
        let successful = crate::CellExit::from_reply(
            execution,
            &complete,
            owner.cleanup().unwrap().is_confirmed(),
            false,
        );
        assert_eq!(successful.cause, crate::CellExitCause::FullReturn);
        assert!(
            successful.permits_context_commit(),
            "successful execution has an independent resource-only cleanup requirement"
        );

        // Reuse only the already-issued immutable observation. Earlier unknown
        // use must survive both report orders and retain its exact input owner.
        for uncertain_first in [false, true] {
            let retained = RetainedActorExit::new();
            let ticket = admitted_compiler(&services, &retained);
            let file = Arc::new(tempfile::tempfile().unwrap());
            let weak = Arc::downgrade(&file);
            let result = ticket.run_with_close(|close| {
                assert!(tidepool_extract_cmd::retain_compiler_input_file(file));
                for report in if uncertain_first {
                    [uncertain_close(), issued.clone()]
                } else {
                    [issued.clone(), uncertain_close()]
                } {
                    close(report);
                }
                Err::<(), _>("earlier uncertain input use")
            });
            retained.retain_cleanup(clean_actor_cleanup(actor));
            assert_eq!(result.action(), &Err("earlier uncertain input use"));
            assert!(matches!(
                result.close(),
                tidepool_runtime::CompilerTransactionClose::Unconfirmed(_)
            ));
            assert!(!retained.cleanup().unwrap().is_confirmed());
            assert!(weak.upgrade().is_some());
            drop(result);
            drop(retained);
            assert!(weak.upgrade().is_none());
        }
    }

    #[test]
    fn completed_compiler_close_is_retained_before_actor_stop() {
        let services = crate::capabilities::WorkbenchServices::new();
        let owner = RetainedActorExit::new();
        let ticket = admitted_compiler(&services, &owner);
        assert_eq!(
            ticket.run(|close| {
                close(tidepool_runtime::CompilerTransactionClose::Clean);
                Err::<(), _>("primary failure")
            }),
            Err("primary failure")
        );
        owner.retain_cleanup(clean_actor_cleanup(crate::ActorRef::first(crate::ActorId(
            1,
        ))));
        owner.publish(completed("stopped after close")).unwrap();
        assert!(owner.cleanup().unwrap().is_confirmed());
        assert_eq!(
            owner.compiler_close_observations(),
            vec![CompilerWorkClose::Settled(
                tidepool_runtime::CompilerTransactionClose::Clean
            )]
        );
    }

    #[test]
    fn abandoned_compiler_obligation_cannot_certify_actor_cleanup() {
        let services = crate::capabilities::WorkbenchServices::new();
        let owner = RetainedActorExit::new();
        let ticket = admitted_compiler(&services, &owner);
        owner.retain_cleanup(clean_actor_cleanup(crate::ActorRef::first(crate::ActorId(
            1,
        ))));
        drop(ticket);
        assert!(!owner.cleanup().unwrap().is_confirmed());
        assert_eq!(
            owner.compiler_close_observations(),
            vec![CompilerWorkClose::Abandoned]
        );
    }

    fn completed(summary: &str) -> ActorTerminal {
        ActorTerminal {
            kind: ActorExitKind::Completed,
            summary: summary.into(),
            diagnostic: None,
        }
    }

    #[test]
    fn terminal_preserves_native_carrier_refusal_scope() {
        use tidepool_toolchain::artifact_inventory::{
            ArtifactBinding, ArtifactId, ArtifactInventoryFailure, ArtifactSelectionId,
            NativeAdmissionRefusal,
        };
        use tidepool_toolchain::failclass::{
            CompileFailureCause, FailureClass, FailureEnvelope, Phase,
        };
        let selected = ArtifactBinding {
            artifact: ArtifactId([3; 32]),
            selection: ArtifactSelectionId([4; 32]),
        };
        let cause = CompileFailureCause::ArtifactInventory {
            failure: ArtifactInventoryFailure::NativeGroupUnavailable {
                artifact: selected.artifact,
                original_ordinal: 296,
            },
            native_refusal: Some(NativeAdmissionRefusal::InputNoCompatibleCandidate {
                selected_original: Some(selected),
                canonical: ArtifactId([5; 32]),
                selected_canonical: None,
            }),
        };
        let terminal = ActorTerminal::failed(
            "admission refused".into(),
            Some(FailureEnvelope {
                class: FailureClass::VersionSkew,
                phase: Phase::Compile,
                compiler_close: None,
                cause: Some(cause.clone()),
                message: "native group admission refused".into(),
            }),
        );
        let encoded = serde_json::to_value(&terminal).unwrap();
        assert_eq!(
            encoded["diagnostic"]["cause"]["native_refusal"]["selected_original"],
            serde_json::to_value(selected).unwrap()
        );
        assert_eq!(
            encoded["diagnostic"]["cause"]["native_refusal"]["reason"],
            "input_no_compatible_candidate"
        );
        let restored: ActorTerminal = serde_json::from_value(encoded).unwrap();
        assert_eq!(restored.diagnostic.unwrap().cause, Some(cause));
    }

    #[test]
    fn terminal_retains_bounded_diagnostic_and_serializes_original_category() {
        use tidepool_toolchain::failclass::{
            CompileFailureCause, FailureClass, FailureEnvelope, Phase,
        };
        let original = FailureEnvelope {
            class: FailureClass::UserHaskell,
            phase: Phase::Compile,
            compiler_close: None,
            cause: Some(CompileFailureCause::SourceDiagnostics),
            message: format!(
                "FailureOrigin.hs:4:9\n{}\nmissingChildFailureOrigin",
                "αβγ\n".repeat(10_000)
            ),
        };
        let raw = ActorTerminal {
            kind: ActorExitKind::Failed,
            summary: "Haskell compilation failed (1 diagnostic)".into(),
            diagnostic: Some(original.clone()),
        };
        let intent = RetainedActorExit::new();
        let terminal = intent.request_shutdown(raw.clone());
        assert_eq!(intent.requested_shutdown(), Some(terminal.clone()));
        assert_eq!(
            intent.claim_before_shutdown(|| panic!("intent already owns retirement")),
            Err(terminal.clone())
        );
        assert_eq!(terminal, ActorTerminal::failed(raw.summary, raw.diagnostic));
        let diagnostic = terminal.diagnostic.as_ref().expect("original diagnostic");
        assert_eq!(diagnostic.class, original.class);
        assert_eq!(diagnostic.phase, original.phase);
        assert_eq!(diagnostic.cause, original.cause);
        assert!(diagnostic.message.len() <= RETAINED_FAILURE_MESSAGE_BYTES);
        assert!(diagnostic.message.starts_with("FailureOrigin.hs:4:9"));
        assert!(diagnostic.message.ends_with("missingChildFailureOrigin"));
        let encoded = serde_json::to_value(&terminal).expect("operator terminal evidence");
        assert_eq!(encoded["diagnostic"]["class"], "user-haskell");
        assert_eq!(encoded["diagnostic"]["phase"], "compile");
        assert_eq!(
            encoded["diagnostic"]["cause"],
            serde_json::to_value(&diagnostic.cause).unwrap()
        );
        assert_eq!(encoded["diagnostic"]["message"], diagnostic.message);
        let retained = RetainedActorExit::new();
        retained.publish(terminal.clone()).unwrap();
        assert!(retained.publish(completed("later cleanup")).is_err());
        assert_eq!(retained.get(), Some(terminal));
        assert!(serde_json::to_value(completed("ordinary exit"))
            .unwrap()
            .get("diagnostic")
            .is_none());
    }

    #[test]
    fn terminal_deserialization_bounds_diagnostics_and_refuses_malformed_categories() {
        let terminal = serde_json::json!({
            "kind": "failed", "summary": "concise original summary",
            "diagnostic": {
                "class": "user-haskell", "phase": "compile",
                "message": "λ\n".repeat(RETAINED_FAILURE_MESSAGE_BYTES),
            },
        });
        // Cause encoding is owned by the existing classifier, not duplicated here.
        let mut terminal = terminal;
        terminal["diagnostic"]["cause"] = serde_json::to_value(
            tidepool_toolchain::failclass::CompileFailureCause::SourceDiagnostics,
        )
        .unwrap();
        let parsed: ActorTerminal = serde_json::from_value(terminal.clone()).unwrap();
        let diagnostic = parsed.diagnostic.as_ref().unwrap();
        assert!(diagnostic.message.len() <= RETAINED_FAILURE_MESSAGE_BYTES);
        assert_eq!(
            diagnostic.class,
            tidepool_toolchain::failclass::FailureClass::UserHaskell
        );
        assert_eq!(
            diagnostic.phase,
            tidepool_toolchain::failclass::Phase::Compile
        );
        assert_eq!(parsed.summary, "concise original summary");
        for (key, invalid) in [
            ("class", serde_json::json!("invented-class")),
            ("phase", serde_json::json!("invented-phase")),
            ("cause", serde_json::json!({"invented": true})),
            ("message", serde_json::json!(17)),
            ("extra", serde_json::json!("unchecked metadata")),
        ] {
            let mut malformed = terminal.clone();
            malformed["diagnostic"][key] = invalid;
            assert!(serde_json::from_value::<ActorTerminal>(malformed).is_err());
        }
        let mut unknown_terminal_field = terminal;
        unknown_terminal_field["extra"] = serde_json::json!("unchecked field");
        assert!(serde_json::from_value::<ActorTerminal>(unknown_terminal_field).is_err());
    }

    #[test]
    fn lifecycle_retains_current_and_delivers_each_transition_until_detached() {
        let retained = RetainedActorExit::new();
        assert_eq!(retained.lifecycle(), ActorLifecycle::Live);
        let (send, receive) = std::sync::mpsc::channel();
        let connection = retained.connect_lifecycle(move |event| send.send(event).is_ok());
        assert_eq!(
            receive.try_iter().collect::<Vec<_>>(),
            vec![ActorLifecycle::Live]
        );
        let (late_send, late_receive) = std::sync::mpsc::channel();
        let _late = retained.connect_lifecycle(move |event| late_send.send(event).is_ok());
        drop(connection);
        retained.publish(completed("done")).unwrap();
        assert!(receive.try_iter().next().is_none());
        assert_eq!(
            late_receive.try_iter().collect::<Vec<_>>(),
            vec![
                ActorLifecycle::Live,
                ActorLifecycle::Exited(completed("done"))
            ]
        );
        assert_eq!(
            retained.lifecycle(),
            ActorLifecycle::Exited(completed("done"))
        );
        assert_eq!(retained.get(), Some(completed("done")));
        assert!(late_receive.try_iter().next().is_none());
        let (final_send, final_receive) = std::sync::mpsc::channel();
        let _terminal = retained.connect_lifecycle(move |event| final_send.send(event).is_ok());
        assert_eq!(
            final_receive.try_iter().collect::<Vec<_>>(),
            vec![ActorLifecycle::Exited(completed("done"))]
        );
        assert!(retained.state.lifecycle.lock().connections.is_empty());
    }

    #[test]
    fn lifecycle_attachment_racing_publication_never_misses_or_duplicates_exit() {
        for _ in 0..32 {
            let retained = RetainedActorExit::new();
            let barrier = Arc::new(std::sync::Barrier::new(2));
            let publisher = retained.clone();
            let publish_barrier = barrier.clone();
            let task = std::thread::spawn(move || {
                publish_barrier.wait();
                publisher.publish(completed("done")).unwrap();
            });
            let (send, receive) = std::sync::mpsc::channel();
            barrier.wait();
            let _connection = retained.connect_lifecycle(move |event| send.send(event).is_ok());
            task.join().unwrap();
            let events: Vec<_> = receive.try_iter().collect();
            let expected = [
                ActorLifecycle::Live,
                ActorLifecycle::Exited(completed("done")),
            ];
            assert!(!events.is_empty());
            assert!(expected.ends_with(&events), "{events:?}");
        }
    }

    #[test]
    fn concurrent_host_interruption_preserves_the_winning_terminal() {
        for other in [
            ActorExitKind::Completed,
            ActorExitKind::Cancelled,
            ActorExitKind::Failed,
        ] {
            let retained = RetainedActorExit::new();
            let barrier = Arc::new(std::sync::Barrier::new(3));
            let mut workers = Vec::new();
            for kind in [other, ActorExitKind::Interrupted] {
                let owner = retained.clone();
                let barrier = Arc::clone(&barrier);
                workers.push(std::thread::spawn(move || {
                    barrier.wait();
                    let terminal = ActorTerminal::new(kind, "same rendered reason");
                    (terminal.clone(), owner.publish(terminal))
                }));
            }
            barrier.wait();
            let outcomes = workers
                .into_iter()
                .map(|worker| worker.join().unwrap())
                .collect::<Vec<_>>();
            assert_eq!(
                outcomes
                    .iter()
                    .filter(|(_, outcome)| outcome.is_ok())
                    .count(),
                1
            );
            let winner = outcomes
                .iter()
                .find(|(_, outcome)| outcome.is_ok())
                .unwrap()
                .0
                .clone();
            assert_eq!(retained.get(), Some(winner.clone()));
            let loser = outcomes
                .iter()
                .find(|(_, outcome)| outcome.is_err())
                .unwrap();
            assert_eq!(loser.1.as_ref().unwrap_err().existing, winner);
            assert!(retained
                .publish(ActorTerminal::new(ActorExitKind::Interrupted, "late stop"))
                .is_err());
            assert_eq!(retained.get(), Some(winner));
        }
    }

    #[test]
    fn shutdown_intent_does_not_publish_terminal_or_replace_first_request() {
        let retained = RetainedActorExit::new();
        let requested = ActorTerminal {
            kind: ActorExitKind::Cancelled,
            summary: "cancel bootstrap".into(),
            diagnostic: None,
        };
        assert_eq!(retained.request_shutdown(requested.clone()), requested);
        assert_eq!(
            retained.request_shutdown(completed("later request")),
            requested
        );
        assert_eq!(retained.requested_shutdown(), Some(requested.clone()));
        assert_eq!(retained.get(), None);
        retained.publish(requested.clone()).unwrap();
        assert_eq!(retained.get(), Some(requested));
    }

    #[test]
    fn shutdown_intent_prevents_a_later_wake_claim() {
        let owner = RetainedActorExit::new();
        let terminal = completed("retirement owns this boundary");
        owner.request_shutdown(terminal.clone());
        assert_eq!(
            owner.claim_before_shutdown(|| panic!("retirement must refuse native wake")),
            Err(terminal)
        );
    }

    #[test]
    fn shutdown_batch_holds_every_fence_before_admission_wake() {
        let target = RetainedActorExit::new();
        let waiting = RetainedActorExit::new();
        let terminal = ActorTerminal::new(ActorExitKind::Cancelled, "batch retirement");
        let target_changes = target.state.changed.subscribe();
        let waiting_changes = waiting.state.changed.subscribe();
        let control = crate::WorkbenchExecutionControl::untracked();
        control.arm_sleep();
        let claiming_owner = waiting.clone();
        let claiming_control = control.clone();
        let (ready, observation) = std::sync::mpsc::channel();
        let (entered, claiming) = std::sync::mpsc::channel();
        let claimant = std::thread::spawn(move || {
            observation.recv_timeout(Duration::from_secs(5)).unwrap();
            entered.send(()).unwrap();
            claiming_owner.claim_before_shutdown(|| claiming_control.claim_expiry())
        });

        RetainedActorExit::request_shutdown_batch(
            &[
                (target.clone(), terminal.clone()),
                (waiting.clone(), terminal.clone()),
                (
                    target.clone(),
                    completed("duplicate must not replace intent"),
                ),
            ],
            || {
                assert!(target.state.requested_shutdown.try_lock().is_none());
                assert!(waiting.state.requested_shutdown.try_lock().is_none());
                assert!(!target_changes.has_changed().unwrap());
                assert!(!waiting_changes.has_changed().unwrap());
                // Admission closure can make a peer's observation ready before
                // the explicit retirement notification reaches that peer.
                ready.send(()).unwrap();
                claiming.recv_timeout(Duration::from_secs(5)).unwrap();
            },
        );

        assert_eq!(claimant.join().unwrap(), Err(terminal.clone()));
        assert_eq!(target.requested_shutdown(), Some(terminal.clone()));
        assert_eq!(waiting.requested_shutdown(), Some(terminal));
        assert!(target_changes.has_changed().unwrap());
        assert!(waiting_changes.has_changed().unwrap());
        assert!(control.claim_expiry(), "ready wake never claimed execution");
        assert!(target.get().is_none());
        assert!(waiting.get().is_none());
        assert!(target.cleanup().is_none());
        assert!(waiting.cleanup().is_none());
    }

    #[test]
    fn overlapping_shutdown_batches_preserve_one_intent_in_opposite_input_orders() {
        let first = RetainedActorExit::new();
        let second = RetainedActorExit::new();
        let barrier = Arc::new(std::sync::Barrier::new(2));
        let (finished, completions) = std::sync::mpsc::channel();
        let mut workers = Vec::new();
        for (requests, summary) in [
            (vec![first.clone(), second.clone()], "first batch"),
            (vec![second.clone(), first.clone()], "second batch"),
        ] {
            let barrier = barrier.clone();
            let finished = finished.clone();
            workers.push(std::thread::spawn(move || {
                let requests: Vec<_> = requests
                    .into_iter()
                    .map(|owner| (owner, ActorTerminal::new(ActorExitKind::Cancelled, summary)))
                    .collect();
                barrier.wait();
                RetainedActorExit::request_shutdown_batch(&requests, || {});
                finished.send(()).unwrap();
            }));
        }
        for _ in 0..2 {
            completions.recv_timeout(Duration::from_secs(5)).unwrap();
        }
        for worker in workers {
            worker.join().unwrap();
        }
        assert_eq!(first.requested_shutdown(), second.requested_shutdown());
        assert!(matches!(
            first.requested_shutdown(),
            Some(ActorTerminal {
                kind: ActorExitKind::Cancelled,
                ..
            })
        ));
        assert!(first.get().is_none());
        assert!(second.get().is_none());
        assert!(first.cleanup().is_none());
        assert!(second.cleanup().is_none());
    }

    #[test]
    fn shutdown_batch_preserves_completed_exit_prior_intent_and_unsettled_work() {
        let services = crate::capabilities::WorkbenchServices::new();
        let exited = RetainedActorExit::new();
        let prior = RetainedActorExit::new();
        let pending = RetainedActorExit::new();
        exited
            .publish(completed("completed before cancellation"))
            .unwrap();
        let original = ActorTerminal::new(ActorExitKind::Failed, "original retirement");
        prior.request_shutdown(original.clone());
        let ticket = admitted_compiler(&services, &pending);
        let cancellation = ActorTerminal::new(ActorExitKind::Cancelled, "later batch");
        let mut admissions_closed = false;
        RetainedActorExit::request_shutdown_batch(
            &[
                (exited.clone(), cancellation.clone()),
                (prior.clone(), cancellation.clone()),
                (pending.clone(), cancellation.clone()),
            ],
            || admissions_closed = true,
        );
        assert!(admissions_closed);
        assert_eq!(
            exited.get(),
            Some(completed("completed before cancellation"))
        );
        assert!(exited.requested_shutdown().is_none());
        assert_eq!(prior.requested_shutdown(), Some(original));
        assert_eq!(pending.requested_shutdown(), Some(cancellation));
        assert_eq!(
            pending.compiler_close_observations(),
            vec![CompilerWorkClose::Pending]
        );
        drop(ticket);
        assert_eq!(
            pending.compiler_close_observations(),
            vec![CompilerWorkClose::Abandoned]
        );
        assert!(exited.cleanup().is_none());
        assert!(prior.cleanup().is_none());
        assert!(pending.cleanup().is_none());
    }

    #[test]
    fn wake_claim_orders_before_concurrent_shutdown_intent() {
        let owner = RetainedActorExit::new();
        let control = crate::WorkbenchExecutionControl::untracked();
        control.arm_sleep();
        let claiming_owner = owner.clone();
        let claiming_control = control.clone();
        let (entered, observed) = std::sync::mpsc::channel();
        let (release, proceed) = std::sync::mpsc::channel();
        let claiming = std::thread::spawn(move || {
            claiming_owner.claim_before_shutdown(|| {
                entered.send(()).unwrap();
                proceed.recv().unwrap();
                claiming_control.claim_expiry()
            })
        });
        observed.recv().unwrap();
        let retiring_owner = owner.clone();
        let (started, starting) = std::sync::mpsc::channel();
        let (done, completed_request) = std::sync::mpsc::channel();
        let retiring = std::thread::spawn(move || {
            started.send(()).unwrap();
            let terminal = retiring_owner.request_shutdown(completed("later retirement"));
            done.send(terminal).unwrap();
        });
        starting.recv().unwrap();
        assert!(matches!(
            completed_request.try_recv(),
            Err(std::sync::mpsc::TryRecvError::Empty)
        ));
        release.send(()).unwrap();
        assert_eq!(claiming.join().unwrap(), Ok(true));
        let terminal = completed_request.recv().unwrap();
        retiring.join().unwrap();
        assert_eq!(owner.requested_shutdown(), Some(terminal));
        assert!(control.request_cancellation());
        // The wake claim precedes shutdown, but the resumed cell remains
        // cancellable until its own terminal publication.
        control.finish_sleep();
        assert!(control.cancellation_requested());
        assert!(!control.claim_expiry());
    }

    #[tokio::test]
    async fn observation_is_repeatable_before_and_after_publication() {
        let retained = RetainedActorExit::new();
        let waiting = retained.clone();
        let mut waiter = Box::pin(waiting.wait());
        std::future::poll_fn(|context| {
            assert!(std::future::Future::poll(waiter.as_mut(), context).is_pending());
            std::task::Poll::Ready(())
        })
        .await;
        retained.publish(completed("done")).expect("first publish");

        assert_eq!(waiter.await, completed("done"));
        assert_eq!(retained.wait().await, completed("done"));
        assert_eq!(retained.get(), Some(completed("done")));
    }

    #[test]
    fn competing_publication_preserves_the_first_result() {
        let retained = RetainedActorExit::new();
        retained.publish(completed("first")).expect("first publish");

        let error = retained
            .publish(ActorTerminal {
                kind: ActorExitKind::Failed,
                summary: "second".into(),
                diagnostic: None,
            })
            .expect_err("second publish must fail");

        assert_eq!(error.existing, completed("first"));
        assert_eq!(retained.get(), Some(completed("first")));
    }
}
