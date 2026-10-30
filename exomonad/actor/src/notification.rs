//! One-way notification commands addressed to the existing deployment owner.
//!
//! These one-shot handoffs are not response obligations or a receipt registry.
//! Rust checks actor authority before handing a command to the host; the host
//! checks the receipt against its exact durable inbox and retained payload owner.
use parking_lot::Mutex;
use tokio::sync::oneshot;

use crate::ActorRef;
use std::sync::Arc;

/// Immutable registry events. Constructing this observation does not issue a
/// delivery offer or authorize admission to an actor inbox.
#[derive(Clone, Debug)]
pub enum ModelNotice {
    Watch(crate::request::WatchNotification),
    Settlement(crate::request::SettlementNotification),
}

impl ModelNotice {
    pub fn owner(&self) -> ActorRef {
        match self {
            Self::Watch(notice) => notice.owner,
            Self::Settlement(notice) => notice.owner,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ModelNoticeRefusal {
    Unavailable,
    WrongIncarnation,
    ReceiptMismatch,
    StorageFailure(String),
    UncertainWrite(String),
    Dropped,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelNoticeAdmission {
    pub owner: ActorRef,
    pub key: String,
    pub inbox: String,
    pub sequence: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ModelNoticeOutcome {
    Pending,
    Offered,
    Accepted(ModelNoticeAdmission),
    Rejected(ModelNoticeRefusal),
    Unconfirmed(ModelNoticeRefusal),
}

/// The original registry queue retains this state through host handoff. It
/// contains no host, inbox, executable actor handle or retry callback.
pub(crate) struct ModelNoticeState {
    key: String,
    notice: ModelNotice,
    outcome: Mutex<ModelNoticeOutcome>,
}

impl ModelNoticeState {
    pub(crate) fn new(key: String, notice: ModelNotice) -> Arc<Self> {
        Arc::new(Self {
            key,
            notice,
            outcome: Mutex::new(ModelNoticeOutcome::Pending),
        })
    }

    pub(crate) fn key(&self) -> &str {
        &self.key
    }
    pub(crate) fn notice(&self) -> &ModelNotice {
        &self.notice
    }
    pub(crate) fn outcome(&self) -> ModelNoticeOutcome {
        self.outcome.lock().clone()
    }

    pub(crate) fn offer(self: &Arc<Self>) -> Option<ModelNoticeDelivery> {
        let mut outcome = self.outcome.lock();
        if *outcome != ModelNoticeOutcome::Pending {
            return None;
        }
        *outcome = ModelNoticeOutcome::Offered;
        Some(ModelNoticeDelivery {
            offer: Arc::new(ModelNoticeOffer {
                state: self.clone(),
            }),
        })
    }
}

struct ModelNoticeOffer {
    state: Arc<ModelNoticeState>,
}

impl Drop for ModelNoticeOffer {
    fn drop(&mut self) {
        let mut outcome = self.state.outcome.lock();
        if *outcome == ModelNoticeOutcome::Offered {
            *outcome = ModelNoticeOutcome::Unconfirmed(ModelNoticeRefusal::Dropped);
        }
    }
}

/// Clones share one registry-issued transfer, never a second subscription.
/// Accepted custody remains observable for this offer's whole lifetime, even
/// after the inbox's bounded receipt evidence has been evicted. Offers and
/// command/request settlement are process-local; serialized observations cannot
/// recreate an offer after restart.
#[derive(Clone)]
pub struct ModelNoticeDelivery {
    offer: Arc<ModelNoticeOffer>,
}

impl ModelNoticeDelivery {
    pub fn key(&self) -> &str {
        self.offer.state.key()
    }
    pub fn notice(&self) -> &ModelNotice {
        self.offer.state.notice()
    }
    pub fn owner(&self) -> ActorRef {
        self.notice().owner()
    }
    pub fn outcome(&self) -> ModelNoticeOutcome {
        self.offer.state.outcome()
    }

    /// Serialize the entire acceptance attempt, including synchronous durable
    /// publication. A delayed clone cannot pass an earlier Offered check and
    /// publish after the bounded inbox receipt has been evicted.
    pub fn admit_to_inbox(
        &self,
        inbox: String,
        publish: impl FnOnce() -> Result<u64, ModelNoticeRefusal>,
    ) -> Result<(), ModelNoticeRefusal> {
        let mut outcome = self.offer.state.outcome.lock();
        match &*outcome {
            ModelNoticeOutcome::Accepted(previous) => {
                return if previous.owner == self.owner()
                    && previous.key == self.key()
                    && previous.inbox == inbox
                {
                    Ok(())
                } else {
                    Err(ModelNoticeRefusal::ReceiptMismatch)
                }
            }
            ModelNoticeOutcome::Rejected(reason) | ModelNoticeOutcome::Unconfirmed(reason) => {
                return Err(reason.clone())
            }
            ModelNoticeOutcome::Pending => return Err(ModelNoticeRefusal::ReceiptMismatch),
            ModelNoticeOutcome::Offered => {}
        }
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(publish)) {
            Ok(Ok(sequence)) if sequence > 0 && !inbox.is_empty() => {
                *outcome = ModelNoticeOutcome::Accepted(ModelNoticeAdmission {
                    owner: self.owner(),
                    key: self.key().to_owned(),
                    inbox,
                    sequence,
                });
                Ok(())
            }
            Ok(Ok(_)) => {
                *outcome = ModelNoticeOutcome::Unconfirmed(ModelNoticeRefusal::ReceiptMismatch);
                Err(ModelNoticeRefusal::ReceiptMismatch)
            }
            Ok(Err(reason)) => {
                *outcome = match &reason {
                    ModelNoticeRefusal::UncertainWrite(_) | ModelNoticeRefusal::Dropped => {
                        ModelNoticeOutcome::Unconfirmed(reason.clone())
                    }
                    _ => ModelNoticeOutcome::Rejected(reason.clone()),
                };
                Err(reason)
            }
            Err(panic) => {
                *outcome = ModelNoticeOutcome::Unconfirmed(ModelNoticeRefusal::Dropped);
                drop(outcome);
                std::panic::resume_unwind(panic)
            }
        }
    }

    pub fn rejected(&self, reason: ModelNoticeRefusal) {
        let mut outcome = self.offer.state.outcome.lock();
        if *outcome == ModelNoticeOutcome::Offered {
            *outcome = ModelNoticeOutcome::Rejected(reason);
        }
    }

    pub fn unconfirmed(&self, reason: ModelNoticeRefusal) {
        let mut outcome = self.offer.state.outcome.lock();
        if *outcome == ModelNoticeOutcome::Offered {
            *outcome = ModelNoticeOutcome::Unconfirmed(reason);
        }
    }
}

impl std::fmt::Debug for ModelNoticeDelivery {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ModelNoticeDelivery")
            .field("key", &self.key())
            .field("notice", self.notice())
            .field("outcome", &self.outcome())
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, tidepool_bridge_derive::ToHaskell)]
pub enum NotificationError {
    #[haskell(module = "Tidepool.Effects.Core", name = "NotificationUnauthorized")]
    Unauthorized,
    #[haskell(module = "Tidepool.Effects.Core", name = "NotificationUnavailable")]
    Unavailable,
    #[haskell(module = "Tidepool.Effects.Core", name = "NotificationInvalidReceipt")]
    InvalidReceipt,
    #[haskell(
        module = "Tidepool.Effects.Core",
        name = "NotificationAdmissionUnconfirmed"
    )]
    Unconfirmed(String),
    #[haskell(module = "Tidepool.Effects.Core", name = "NotificationStorageFailure")]
    StorageFailure(String),
}

#[derive(Debug, Clone, PartialEq, Eq, tidepool_bridge_derive::ToHaskell)]
pub enum NotificationState {
    #[haskell(module = "Tidepool.Effects.Core", name = "NotificationAccepted")]
    Accepted,
    #[haskell(module = "Tidepool.Effects.Core", name = "NotificationPresented")]
    Presented,
    #[haskell(module = "Tidepool.Effects.Core", name = "NotificationUnconfirmed")]
    Unconfirmed,
}

/// An opaque observation locator, not authority to mutate or retry delivery.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotificationReceipt {
    pub(crate) owner: ActorRef,
    pub(crate) target: ActorRef,
    pub(crate) inbox: String,
    pub(crate) sequence: u64,
}

impl NotificationReceipt {
    pub fn owner(&self) -> ActorRef {
        self.owner
    }
    pub fn target(&self) -> ActorRef {
        self.target
    }
    pub fn inbox(&self) -> &str {
        &self.inbox
    }
    pub fn sequence(&self) -> u64 {
        self.sequence
    }
}

/// Host handoff for admission to one exact target's durable inbox.
pub struct NotificationSend {
    pub(crate) owner: ActorRef,
    pub(crate) target: ActorRef,
    pub(crate) message: String,
    pub(crate) reply:
        Mutex<Option<oneshot::Sender<Result<NotificationReceipt, NotificationError>>>>,
}

impl NotificationSend {
    pub fn owner(&self) -> ActorRef {
        self.owner
    }
    pub fn target(&self) -> ActorRef {
        self.target
    }
    pub fn message(&self) -> &str {
        &self.message
    }

    /// Call only after the existing inbox has durably accepted the payload.
    /// A lost waiter does not undo publication and must not trigger replay.
    pub fn admitted(&self, inbox: String, sequence: u64) {
        if let Some(reply) = self.reply.lock().take() {
            // best-effort: a lost waiter does not undo publication (see doc
            // comment above) and the caller may already have stopped waiting.
            reply
                .send(Ok(NotificationReceipt {
                    owner: self.owner,
                    target: self.target,
                    inbox,
                    sequence,
                }))
                .ok();
        }
    }

    pub fn rejected(&self, error: NotificationError) {
        if let Some(reply) = self.reply.lock().take() {
            // best-effort: the waiter may already have stopped waiting.
            reply.send(Err(error)).ok();
        }
    }
}

/// The host must validate owner, incarnation, inbox identity and retained row.
pub struct NotificationPoll {
    pub(crate) owner: ActorRef,
    pub(crate) receipt: NotificationReceipt,
    pub(crate) reply: Mutex<Option<oneshot::Sender<Result<NotificationState, NotificationError>>>>,
}

impl NotificationPoll {
    pub fn owner(&self) -> ActorRef {
        self.owner
    }
    pub fn receipt(&self) -> &NotificationReceipt {
        &self.receipt
    }
    pub fn observed(&self, result: Result<NotificationState, NotificationError>) {
        if let Some(reply) = self.reply.lock().take() {
            // best-effort: the poller may already have stopped waiting.
            reply.send(result).ok();
        }
    }
}

pub(crate) type NotificationReceiptWire = ((i64, i64), ((i64, i64), (String, i64)));

impl NotificationReceipt {
    pub(crate) fn from_wire(
        (owner, (target, (inbox, sequence))): NotificationReceiptWire,
    ) -> Result<Self, NotificationError> {
        let address = |(id, incarnation): (i64, i64)| -> Result<ActorRef, NotificationError> {
            if id < 0 || incarnation <= 0 {
                return Err(NotificationError::InvalidReceipt);
            }
            Ok(ActorRef {
                id: crate::ActorId(id as u64),
                incarnation: crate::Incarnation(incarnation as u64),
            })
        };
        if sequence <= 0 || inbox.is_empty() {
            return Err(NotificationError::InvalidReceipt);
        }
        Ok(Self {
            owner: address(owner)?,
            target: address(target)?,
            inbox,
            sequence: sequence as u64,
        })
    }

    pub(crate) fn into_wire(self) -> Result<NotificationReceiptWire, NotificationError> {
        if self.sequence == 0 || self.inbox.is_empty() {
            return Err(NotificationError::InvalidReceipt);
        }
        let integer = |value| i64::try_from(value).map_err(|_| NotificationError::InvalidReceipt);
        Ok((
            (
                integer(self.owner.id.0)?,
                integer(self.owner.incarnation.0)?,
            ),
            (
                (
                    integer(self.target.id.0)?,
                    integer(self.target.incarnation.0)?,
                ),
                (self.inbox, integer(self.sequence)?),
            ),
        ))
    }
}

impl NotificationSend {
    pub(crate) fn new(
        owner: ActorRef,
        target: ActorRef,
        message: String,
    ) -> (
        Self,
        oneshot::Receiver<Result<NotificationReceipt, NotificationError>>,
    ) {
        let (reply, receive) = oneshot::channel();
        (
            Self {
                owner,
                target,
                message,
                reply: Mutex::new(Some(reply)),
            },
            receive,
        )
    }
}

impl NotificationPoll {
    pub(crate) fn new(
        owner: ActorRef,
        receipt: NotificationReceipt,
    ) -> Result<
        (
            Self,
            oneshot::Receiver<Result<NotificationState, NotificationError>>,
        ),
        NotificationError,
    > {
        if receipt.owner != owner {
            return Err(NotificationError::Unauthorized);
        }
        let (reply, receive) = oneshot::channel();
        Ok((
            Self {
                owner,
                receipt,
                reply: Mutex::new(Some(reply)),
            },
            receive,
        ))
    }
}

// Bound the host handoff without retrying a command whose publication may have
// occurred. This is not a provider presentation timeout or a request deadline.
pub(crate) async fn receive_admission(
    receive: oneshot::Receiver<Result<NotificationReceipt, NotificationError>>,
) -> Result<NotificationReceipt, NotificationError> {
    match tokio::time::timeout(std::time::Duration::from_secs(30), receive).await {
        Ok(Ok(result)) => result,
        _ => Err(NotificationError::Unconfirmed(
            "notification host admission result unavailable".into(),
        )),
    }
}

pub(crate) async fn receive_observation(
    receive: oneshot::Receiver<Result<NotificationState, NotificationError>>,
) -> Result<NotificationState, NotificationError> {
    match tokio::time::timeout(std::time::Duration::from_secs(30), receive).await {
        Ok(Ok(result)) => result,
        _ => Err(NotificationError::Unavailable),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn actor(id: u64, incarnation: u64) -> ActorRef {
        ActorRef {
            id: crate::ActorId(id),
            incarnation: crate::Incarnation(incarnation),
        }
    }

    #[tokio::test]
    async fn notification_admission_correlates_once_without_a_response_obligation() {
        let (command, receive) = NotificationSend::new(actor(1, 2), actor(3, 4), "one way".into());
        assert_eq!(command.owner(), actor(1, 2));
        assert_eq!(command.target(), actor(3, 4));
        assert_eq!(command.message(), "one way");
        command.admitted("run/3/4".into(), 7);
        command.rejected(NotificationError::Unavailable);
        let receipt = receive_admission(receive).await.unwrap();
        assert_eq!(
            receipt.clone().into_wire().unwrap(),
            ((1, 2), ((3, 4), ("run/3/4".into(), 7)))
        );
        assert_eq!(
            NotificationReceipt::from_wire(receipt.clone().into_wire().unwrap()).unwrap(),
            receipt
        );
        assert!(matches!(
            NotificationPoll::new(actor(1, 3), receipt.clone()),
            Err(NotificationError::Unauthorized)
        ));
        assert!(matches!(
            NotificationPoll::new(actor(9, 2), receipt.clone()),
            Err(NotificationError::Unauthorized)
        ));
        let (poll, receive) = NotificationPoll::new(actor(1, 2), receipt).unwrap();
        poll.observed(Ok(NotificationState::Accepted));
        poll.observed(Ok(NotificationState::Presented));
        assert_eq!(
            receive_observation(receive).await,
            Ok(NotificationState::Accepted)
        );
    }

    #[tokio::test]
    async fn notification_lost_host_reply_is_uncertain_not_retryable_admission() {
        let (command, receive) =
            NotificationSend::new(actor(1, 1), actor(2, 1), "may be published".into());
        drop(command);
        assert!(matches!(
            receive_admission(receive).await,
            Err(NotificationError::Unconfirmed(_))
        ));
        let (command, receive) =
            NotificationSend::new(actor(1, 1), actor(2, 1), "not published".into());
        command.rejected(NotificationError::Unavailable);
        assert_eq!(
            receive_admission(receive).await,
            Err(NotificationError::Unavailable)
        );
    }

    #[test]
    fn notification_receipt_rejects_malformed_wire_before_host_observation() {
        let good = ((1, 1), (2, 1), "run/2/1".to_owned(), 5);
        assert!(
            NotificationReceipt::from_wire((good.0, (good.1, (good.2.clone(), good.3)))).is_ok()
        );
        for bad in [
            ((-1, 1), good.1, good.2.clone(), good.3),
            ((1, 0), good.1, good.2.clone(), good.3),
            (good.0, (2, -1), good.2.clone(), good.3),
            (good.0, good.1, String::new(), good.3),
            (good.0, good.1, good.2.clone(), 0),
            (good.0, good.1, good.2.clone(), -1),
        ] {
            assert_eq!(
                NotificationReceipt::from_wire((bad.0, (bad.1, (bad.2, bad.3)))),
                Err(NotificationError::InvalidReceipt)
            );
        }
        let too_large = NotificationReceipt {
            owner: actor(u64::MAX, 1),
            target: actor(2, 1),
            inbox: good.2,
            sequence: 5,
        };
        assert_eq!(
            too_large.into_wire(),
            Err(NotificationError::InvalidReceipt)
        );
    }
}

#[cfg(test)]
mod model_notice_tests {
    use super::*;

    fn issued() -> Arc<ModelNoticeState> {
        let owner = ActorRef::first(crate::ActorId(81));
        ModelNoticeState::new(
            "one-subscription".into(),
            ModelNotice::Settlement(crate::request::SettlementNotification {
                owner,
                request: crate::RequestId(1),
                label: "done".into(),
                transition: crate::SettlementTransition::Ready,
                reply_preview: None,
                target_path: None,
                target_revision: None,
                command_job: None,
                occurred_at_unix_ms: 1,
                sequence: crate::request::ActorEventSequence(1),
                watermark: crate::request::ActorEventSequence(1),
            }),
        )
    }

    #[test]
    fn offer_drop_refusal_and_uncertain_write_cannot_become_acceptance() {
        let state = issued();
        let offer = state.offer().unwrap();
        let clone = offer.clone();
        drop(offer);
        assert_eq!(state.outcome(), ModelNoticeOutcome::Offered);
        drop(clone);
        assert_eq!(
            state.outcome(),
            ModelNoticeOutcome::Unconfirmed(ModelNoticeRefusal::Dropped)
        );
        assert!(state.offer().is_none());
        for reason in [
            ModelNoticeRefusal::WrongIncarnation,
            ModelNoticeRefusal::Unavailable,
            ModelNoticeRefusal::UncertainWrite("append may have committed".into()),
        ] {
            let state = issued();
            let offer = state.offer().unwrap();
            assert_eq!(
                offer.admit_to_inbox("inbox".into(), || Err(reason.clone())),
                Err(reason.clone())
            );
            let before = state.outcome();
            assert_eq!(
                offer.admit_to_inbox("inbox".into(), || panic!("cannot retry refused custody")),
                Err(reason)
            );
            assert_eq!(state.outcome(), before);
        }
    }

    #[test]
    fn panic_during_admission_retains_uncertainty() {
        let state = issued();
        let offer = state.offer().unwrap();
        assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = offer.admit_to_inbox("inbox".into(), || panic!("lost after append"));
        }))
        .is_err());
        assert_eq!(
            state.outcome(),
            ModelNoticeOutcome::Unconfirmed(ModelNoticeRefusal::Dropped)
        );
    }

    #[test]
    fn duplicate_clones_serialize_full_publication_and_retain_exact_acceptance() {
        let state = issued();
        let first = state.offer().unwrap();
        let delayed = first.clone();
        let retained = first.clone();
        let (entered, first_entered) = std::sync::mpsc::channel();
        let (release, resume) = std::sync::mpsc::channel();
        let (started, second_started) = std::sync::mpsc::channel();
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let first_calls = calls.clone();
        let a = std::thread::spawn(move || {
            first.admit_to_inbox("inbox".into(), || {
                first_calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                entered.send(()).unwrap();
                resume.recv().unwrap();
                Ok(17)
            })
        });
        first_entered.recv().unwrap();
        let second_calls = calls.clone();
        let b = std::thread::spawn(move || {
            started.send(()).unwrap();
            delayed.admit_to_inbox("inbox".into(), || {
                second_calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                Ok(18)
            })
        });
        second_started.recv().unwrap();
        release.send(()).unwrap();
        assert_eq!(a.join().unwrap(), Ok(()));
        assert_eq!(b.join().unwrap(), Ok(()));
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
        let ModelNoticeOutcome::Accepted(receipt) = state.outcome() else {
            panic!("accepted")
        };
        assert_eq!(receipt.sequence, 17);
        assert_eq!(receipt.inbox, "inbox");
        // Once accepted, a late clone never invokes the publication callback,
        // regardless of what bounded receipt evidence the inbox has evicted.
        let offer = retained;
        assert_eq!(
            offer.admit_to_inbox("inbox".into(), || panic!("must not republish")),
            Ok(())
        );
        assert_eq!(
            offer.admit_to_inbox("another-inbox".into(), || panic!("wrong inbox")),
            Err(ModelNoticeRefusal::ReceiptMismatch)
        );
        offer.rejected(ModelNoticeRefusal::Unavailable);
        assert_eq!(state.outcome(), ModelNoticeOutcome::Accepted(receipt));
    }
}
