//! Atomic ownership and lifecycle registry for resident machines.
//!
//! A session is idle, checked out and running, suspended with one or more
//! parked holes, or terminally wedged. Checkout moves the machine out under a
//! short lock; compilation and execution happen after the lock is released.
//! Machine ownership stays boxed across slot transitions and detached settlement,
//! so moving a checkout never copies a large resident machine onto an async stack.
//! Settlement restores the machine together with the hole set reported by the
//! session itself.
//!
//! [`Checkout`] is the RAII proof of exclusive machine ownership. Each
//! checkout also carries the entry's monotonic epoch. If an entry is removed
//! or replaced while work is in flight, stale settlement drops the returned
//! machine instead of resurrecting or overwriting the newer entry.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use parking_lot::Mutex;
use tidepool_repr::SessionId;
use tokio::sync::{Mutex as AsyncMutex, Notify};

/// Mint a fresh, process-random [`SessionId`]. The one place a `SessionId` is
/// minted from nothing: every session this registry ever holds — the run's
/// root and any later per-child machine — gets its identity from here, never
/// from a caller-local counter or UUID call of its own.
#[must_use]
pub fn fresh_session_id() -> SessionId {
    let id = uuid::Uuid::new_v4();
    let mut bytes = [0_u8; 8];
    bytes.copy_from_slice(&id.as_bytes()[..8]);
    SessionId(u64::from_le_bytes(bytes))
}

/// Why a machine checkout was refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CheckoutError<H> {
    /// No session registered under this id.
    #[error("no session {0}")]
    Unknown(SessionId),
    /// A turn is already executing on this session (its machine is out —
    /// `Slot::Running`). Turns on one session are strictly sequential,
    /// whatever kind of turn it is.
    #[error("session {0} is already running a turn")]
    Running(SessionId),
    /// The session was replaced while this request waited for admission.
    /// The request cannot consume the replacement's machine.
    #[error("session {session} admission belongs to replaced epoch {admitted_epoch}")]
    StaleAdmission {
        session: SessionId,
        admitted_epoch: u64,
    },
    /// A notification-driven checkout wait reached its caller-supplied bound.
    #[error("timed out after {waited:?} waiting to check out session {session}")]
    WaitTimeout {
        session: SessionId,
        waited: std::time::Duration,
    },
    /// A child-run checkout was attempted on a session with no parked hole
    /// (a child reads a suspended parent's world by construction).
    #[error("session {0} has no parked hole; a child run requires a suspended parent")]
    NotSuspended(SessionId),
    /// A resume/abort referenced a hole that is not among this session's
    /// parked holes. Nothing is consumed — the caller can retry with a
    /// member hole (validate-before-consume, at the registry layer).
    #[error("session {session}: no parked hole {attempted:?}{}", if .parked.is_empty() {
        " (session has no parked holes)".to_string()
    } else {
        format!(" (parked: {:?})", .parked)
    })]
    WrongHole {
        session: SessionId,
        attempted: H,
        parked: Vec<H>,
    },
    /// The session is in a TERMINAL slot state (`Wedged`) that refuses every
    /// checkout. `label` is [`Slot::label`]'s string.
    #[error("session {session}: {label}")]
    Terminal { session: SessionId, label: String },
    /// This id WAS a session, but it was retired (removed from the registry
    /// with a known cause — [`SessionRegistry::remove`] or
    /// [`SessionRegistry::settle_retire`]) rather than never having
    /// existed. Distinguished from [`Self::Unknown`] so the reader — often a
    /// coding model driving a resident session — can tell a lost machine
    /// from a typo'd id: the reason names what happened instead of leaving
    /// the caller to guess.
    #[error("session {session} ended earlier: {reason}; start a new session or re-run from the last committed unit")]
    Retired { session: SessionId, reason: String },
}

/// Resident-session registry slot. `Idle`/`Running`/`Suspended` are the
/// live-machine states every consumer shares; `Wedged` is a terminal
/// placeholder some consumers (REPL's single implicit session) use to keep a
/// reason visible for a reaper's TTL window instead of removing the entry
/// outright — a consumer that never constructs it (the harness, which
/// retires the whole node via a different mechanism instead) simply never
/// sees it.
#[derive(Debug)]
pub enum Slot<M, H> {
    Idle(Box<M>),
    /// The machine is out on a turn — a fresh run, a resume, or a child run
    /// over parked frames. `holes` are the parked holes the session had when
    /// it left, carried so reads and errors stay truthful while the machine
    /// is out, and so the panic-safety `Drop` can restore them instead of
    /// losing them.
    Running {
        holes: Vec<H>,
    },
    /// The machine is present with one or more parked holes, each resumable
    /// by identity in any order. Newest last.
    Suspended {
        machine: Box<M>,
        holes: Vec<H>,
    },
    /// The machine is irrecoverably gone (a turn thread that outran its
    /// abort grace, or crashed off the blocking pool) — nothing to restore,
    /// but the reason stays visible until an explicit
    /// [`SessionRegistry::remove`]/reinstall reclaims the slot.
    Wedged {
        since: Instant,
    },
}

/// A [`Slot`]'s shape, without its payload — enough for a caller's own
/// admission policy (e.g. "refuse a fresh run while suspended", a policy the
/// shared `checkout_run` deliberately does NOT enforce since the keyed
/// harness registry treats a run over parked frames as ordinary) without
/// exposing the machine or hole set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SlotKind {
    Idle,
    Running,
    Suspended,
    Wedged,
}

/// The structural checkout a caller wants notification-driven admission for.
#[derive(Debug, Clone, Copy)]
pub enum CheckoutRequest<'h, H> {
    Run,
    Resume(&'h H),
    Child,
}

impl<M, H> Slot<M, H> {
    pub fn kind(&self) -> SlotKind {
        match self {
            Slot::Idle(_) => SlotKind::Idle,
            Slot::Running { .. } => SlotKind::Running,
            Slot::Suspended { .. } => SlotKind::Suspended,
            Slot::Wedged { .. } => SlotKind::Wedged,
        }
    }
}

impl<M, H: std::fmt::Debug> Slot<M, H> {
    /// Human-facing summary of this slot's state — a busy-guard rejection
    /// message, a diagnostic log line, or [`CheckoutError::Terminal`]'s
    /// display all read this one string, so REPL's caller-facing label and
    /// the registry's own error text cannot drift apart.
    pub fn label(&self) -> String {
        match self {
            Slot::Idle(_) => "idle".to_string(),
            Slot::Running { .. } => "running".to_string(),
            Slot::Suspended { holes, .. } => match holes.last() {
                Some(h) => format!("suspended (continuation {h:?})"),
                None => "suspended".to_string(),
            },
            Slot::Wedged { .. } => "wedged (a turn timed out)".to_string(),
        }
    }
}

struct Entry<M, H> {
    epoch: u64,
    availability: std::sync::Arc<SessionAvailability>,
    slot: Slot<M, H>,
}

/// How many retired sessions the registry remembers why they left — see
/// [`CheckoutError::Retired`]. A ring, not a growing log: long-running
/// residents retire many sessions over their life, and only a checkout
/// arriving shortly after the fact needs the reason.
const TOMBSTONE_CAPACITY: usize = 64;

/// One retired session's cause, kept just long enough for a subsequent
/// checkout against the same id to explain itself instead of reporting a
/// bare [`CheckoutError::Unknown`].
struct Tombstone {
    id: SessionId,
    reason: String,
}

#[derive(Default)]
struct SessionAvailability {
    /// Tokio's mutex admits lock waiters in FIFO order. The guard is held
    /// until this queue head actually checks the machine out, preventing a
    /// freshly arriving waiter from barging ahead after a settlement wakeup.
    queue: AsyncMutex<()>,
    changed: Notify,
}

/// The exact registry-entry epoch captured by a read-only removal observer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SessionRemovalWait {
    Removed,
    Replaced { current_epoch: u64 },
    TimedOut,
}

/// Refusal to observe an id that has no current registry entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("cannot observe removal of unregistered session {0}")]
pub struct SessionObservationError(pub SessionId);

/// Read-only observation of one admitted registry epoch. It never owns or
/// cancels the machine's cleanup; it only waits for the entry to change.
pub struct SessionRemovalObserver<'a, M, H> {
    registry: &'a SessionRegistry<M, H>,
    id: SessionId,
    epoch: u64,
    availability: std::sync::Arc<SessionAvailability>,
}

impl<M, H: Clone + PartialEq + std::fmt::Debug> SessionRemovalObserver<'_, M, H> {
    /// Wait for the captured epoch to leave the registry. A replacement of
    /// the same id is reported separately from removal.
    pub async fn wait(&mut self, timeout: std::time::Duration) -> SessionRemovalWait {
        let wait = async {
            loop {
                let changed = self.availability.changed.notified();
                tokio::pin!(changed);
                changed.as_mut().enable();

                let current_epoch = self
                    .registry
                    .slots
                    .lock()
                    .get(&self.id)
                    .map(|entry| entry.epoch);
                match current_epoch {
                    Some(epoch) if epoch == self.epoch => changed.await,
                    Some(current_epoch) => {
                        return SessionRemovalWait::Replaced { current_epoch };
                    }
                    None => return SessionRemovalWait::Removed,
                }
            }
        };

        match tokio::time::timeout(timeout, wait).await {
            Ok(outcome) => outcome,
            Err(_) => SessionRemovalWait::TimedOut,
        }
    }
}

/// The resident-session registry: owns every session's [`Slot`] and gates all
/// machine access through atomic checkout/settlement transitions.
pub struct SessionRegistry<M, H> {
    slots: Mutex<HashMap<SessionId, Entry<M, H>>>,
    next_epoch: AtomicU64,
    /// Bounded memory of why recently-removed sessions left — see
    /// [`Tombstone`] and [`CheckoutError::Retired`].
    tombstones: Mutex<VecDeque<Tombstone>>,
}

impl<M, H> Default for SessionRegistry<M, H> {
    fn default() -> Self {
        SessionRegistry {
            slots: Mutex::new(HashMap::new()),
            next_epoch: AtomicU64::new(1),
            tombstones: Mutex::new(VecDeque::new()),
        }
    }
}

impl<M, H: Clone + PartialEq + std::fmt::Debug> SessionRegistry<M, H> {
    fn fresh_epoch(&self) -> u64 {
        self.next_epoch
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |epoch| {
                epoch.checked_add(1)
            })
            .expect("session epoch space exhausted")
    }

    /// A fresh, empty registry.
    pub fn new() -> Self {
        Self::default()
    }

    /// Capture the exact epoch of a currently registered session. The
    /// observer remains valid after removal and does not acquire machine
    /// custody or alter retirement.
    pub fn observe_removal(
        &self,
        id: SessionId,
    ) -> Result<SessionRemovalObserver<'_, M, H>, SessionObservationError> {
        let slots = self.slots.lock();
        let entry = slots.get(&id).ok_or(SessionObservationError(id))?;
        Ok(SessionRemovalObserver {
            registry: self,
            id,
            epoch: entry.epoch,
            availability: std::sync::Arc::clone(&entry.availability),
        })
    }

    /// Record why `id` left the registry, evicting the oldest tombstone once
    /// the bound is reached.
    fn tombstone(&self, id: SessionId, reason: String) {
        let mut tombstones = self.tombstones.lock();
        if tombstones.len() >= TOMBSTONE_CAPACITY {
            tombstones.pop_front();
        }
        tombstones.push_back(Tombstone { id, reason });
    }

    /// The most recent tombstoned reason for `id`, if it was ever retired
    /// with a known cause and hasn't since aged out of the bound.
    fn retirement_reason(&self, id: SessionId) -> Option<String> {
        self.tombstones
            .lock()
            .iter()
            .rev()
            .find(|tombstone| tombstone.id == id)
            .map(|tombstone| tombstone.reason.clone())
    }

    /// The refusal for a checkout against an id with no live entry — names
    /// the retirement cause when one is remembered, otherwise the plain
    /// [`CheckoutError::Unknown`] (never seen, or aged out of the bound).
    fn unknown_or_retired(&self, id: SessionId) -> CheckoutError<H> {
        match self.retirement_reason(id) {
            Some(reason) => CheckoutError::Retired {
                session: id,
                reason,
            },
            None => CheckoutError::Unknown(id),
        }
    }

    /// Register a freshly-bootstrapped session as `Idle`, minting a fresh
    /// epoch. Returns the previous slot if the id was already present (the
    /// caller decides whether that is a reset or a collision) — this is the
    /// ONE place an entry's epoch is minted, so a caller that never reuses an
    /// id (every consumer today) never needs to think about epochs at all.
    /// Takes the machine already boxed, matching `Slot::Idle`'s own payload,
    /// so the caller controls where the machine is allocated instead of an
    /// internal `Box::new` doing it implicitly.
    pub fn insert_idle(&self, id: SessionId, machine: Box<M>) -> Option<Slot<M, H>> {
        let epoch = self.fresh_epoch();
        let mut slots = self.slots.lock();
        // Replacement keeps one FIFO gate. Requests already queued at the old
        // epoch drain as stale before new requests can acquire the replacement.
        let availability = slots
            .get(&id)
            .map(|entry| std::sync::Arc::clone(&entry.availability))
            .unwrap_or_default();
        let previous = slots
            .insert(
                id,
                Entry {
                    epoch,
                    availability: std::sync::Arc::clone(&availability),
                    slot: Slot::Idle(machine),
                },
            )
            .map(|entry| entry.slot);
        drop(slots);
        availability.changed.notify_waiters();
        previous
    }

    /// [`Self::insert_idle`], but atomically refusing a collision instead of
    /// silently replacing whatever was already at `id`: the check and the
    /// insert happen under the same lock acquisition (`HashMap::entry`), so
    /// there is no window where a caller can observe "no entry yet" and then
    /// have this call clobber a concurrently-inserted one. On `Err`, `id`'s
    /// existing entry is untouched and `machine` is handed back so the
    /// caller can decide what to do with the machine it just built (drop
    /// it, most likely — a `SessionId` collision is not expected in the
    /// first place, never mind a race on one, but silently overwriting a
    /// live session is never safe).
    pub fn try_insert_idle(&self, id: SessionId, machine: Box<M>) -> Result<(), Box<M>> {
        let mut slots = self.slots.lock();
        if slots.contains_key(&id) {
            return Err(machine);
        }
        let epoch = self.fresh_epoch();
        slots.insert(
            id,
            Entry {
                epoch,
                availability: Default::default(),
                slot: Slot::Idle(machine),
            },
        );
        drop(slots);
        Ok(())
    }

    /// Remove a session entirely, returning its slot (drops the machine when
    /// the returned slot is dropped). The get-unstuck / teardown path. A
    /// checkout still outstanding for `id` finds its epoch stale on
    /// settlement and drops its machine instead of resurrecting this entry.
    /// `reason` is recorded in the tombstone ring, so a later checkout against
    /// `id` reports [`CheckoutError::Retired`] naming it.
    pub fn remove(&self, id: SessionId, reason: impl Into<String>) -> Option<Slot<M, H>> {
        let mut slots = self.slots.lock();
        let removed = slots.remove(&id)?;
        // Record retirement before a queued request can observe the absent entry.
        self.tombstone(id, reason.into());
        drop(slots);
        removed.availability.changed.notify_waiters();
        Some(removed.slot)
    }

    /// Read-only access to the machine WITHOUT checking it out — only
    /// succeeds when the machine is actually present in its slot (`Idle` or
    /// `Suspended`). Used for cheap metadata reads that must not disturb the
    /// checkout discipline or race a real checkout — the lock is held only
    /// for the duration of `f`.
    pub fn peek<R>(&self, id: SessionId, f: impl FnOnce(&M) -> R) -> Option<R> {
        match self.slots.lock().get(&id) {
            Some(Entry {
                slot: Slot::Idle(m),
                ..
            }) => Some(f(m)),
            Some(Entry {
                slot: Slot::Suspended { machine, .. },
                ..
            }) => Some(f(machine)),
            _ => None,
        }
    }

    /// This session's current [`Slot::label`], if it has an entry at all.
    pub fn label(&self, id: SessionId) -> Option<String> {
        self.slots.lock().get(&id).map(|e| e.slot.label())
    }

    /// This session's current [`SlotKind`], if it has an entry at all.
    pub fn kind(&self, id: SessionId) -> Option<SlotKind> {
        self.slots.lock().get(&id).map(|e| e.slot.kind())
    }

    /// The `since` timestamp of a `Wedged` entry — `None` if the session has
    /// no entry, or its entry is not `Wedged`.
    pub fn wedged_since(&self, id: SessionId) -> Option<Instant> {
        match self.slots.lock().get(&id) {
            Some(Entry {
                slot: Slot::Wedged { since },
                ..
            }) => Some(*since),
            _ => None,
        }
    }

    /// Check a machine OUT for a new turn: `Idle | Suspended → Running`. A
    /// new turn over PARKED frames is ordinary (the machine's continuation
    /// registry keeps every parked frame rooted while unrelated fragments
    /// run). Refuses a session already running, one that is `Wedged`, or an
    /// unknown id.
    pub fn checkout_run(&self, id: SessionId) -> Result<Checkout<'_, M, H>, CheckoutError<H>> {
        self.checkout_request(id, CheckoutRequest::Run, None)
    }

    /// Wait until `id`'s machine can be checked out for a run.
    ///
    /// Only [`CheckoutError::Running`] waits. Unknown, terminal, and other
    /// structural refusals return immediately. Waiters for this session enter
    /// one FIFO admission gate; settlement wakes that queue head without
    /// disturbing unrelated sessions. No polling interval or
    /// caller-maintained retry flag is involved.
    pub async fn checkout_wait(
        &self,
        id: SessionId,
        request: CheckoutRequest<'_, H>,
        max_wait: std::time::Duration,
    ) -> Result<Checkout<'_, M, H>, CheckoutError<H>> {
        match tokio::time::timeout(max_wait, self.checkout_queued(id, request)).await {
            Ok(result) => result,
            Err(_) => Err(CheckoutError::WaitTimeout {
                session: id,
                waited: max_wait,
            }),
        }
    }

    /// Queue for exclusive machine access without imposing an execution deadline
    /// on another owner. Dropping the future cancels admission; terminal or removed
    /// sessions fail immediately. Callers with an explicit shutdown/deadline policy
    /// can use [`Self::checkout_wait`] over this same FIFO queue.
    pub async fn checkout_queued(
        &self,
        id: SessionId,
        request: CheckoutRequest<'_, H>,
    ) -> Result<Checkout<'_, M, H>, CheckoutError<H>> {
        let (epoch, availability) = {
            let slots = self.slots.lock();
            let entry = slots.get(&id).ok_or_else(|| self.unknown_or_retired(id))?;
            (entry.epoch, std::sync::Arc::clone(&entry.availability))
        };
        let _position = availability.queue.lock().await;
        loop {
            let changed = availability.changed.notified();
            let requested = match &request {
                CheckoutRequest::Run => CheckoutRequest::Run,
                CheckoutRequest::Resume(hole) => CheckoutRequest::Resume(*hole),
                CheckoutRequest::Child => CheckoutRequest::Child,
            };
            let checkout = self.checkout_request(id, requested, Some(epoch));
            match checkout {
                Err(CheckoutError::Running(_)) => changed.await,
                result => return result,
            }
        }
    }

    /// Check a machine OUT to resume/abort one of its parked holes:
    /// `Suspended → Running`, validating `hole` is a MEMBER of the parked
    /// set (any order). A mismatch leaves the slot untouched
    /// ([`CheckoutError::WrongHole`]) — validate-before-consume.
    pub fn checkout_resume(
        &self,
        id: SessionId,
        hole: &H,
    ) -> Result<Checkout<'_, M, H>, CheckoutError<H>> {
        self.checkout_request(id, CheckoutRequest::Resume(hole), None)
    }

    /// Check a machine OUT for a CHILD run over its parked frames:
    /// `Suspended → Running`, requiring at least one parked hole. Otherwise
    /// identical to [`Self::checkout_run`].
    pub fn checkout_child(&self, id: SessionId) -> Result<Checkout<'_, M, H>, CheckoutError<H>> {
        self.checkout_request(id, CheckoutRequest::Child, None)
    }

    fn checkout_request(
        &self,
        id: SessionId,
        request: CheckoutRequest<'_, H>,
        admitted_epoch: Option<u64>,
    ) -> Result<Checkout<'_, M, H>, CheckoutError<H>> {
        let mut slots = self.slots.lock();
        let entry = slots
            .get_mut(&id)
            .ok_or_else(|| self.unknown_or_retired(id))?;
        if let Some(admitted_epoch) = admitted_epoch {
            if entry.epoch != admitted_epoch {
                return Err(CheckoutError::StaleAdmission {
                    session: id,
                    admitted_epoch,
                });
            }
        }
        match &entry.slot {
            Slot::Running { .. } => return Err(CheckoutError::Running(id)),
            Slot::Wedged { .. } => {
                return Err(CheckoutError::Terminal {
                    session: id,
                    label: entry.slot.label(),
                })
            }
            Slot::Idle(_) | Slot::Suspended { .. } => {}
        }
        match request {
            CheckoutRequest::Run => {}
            CheckoutRequest::Resume(hole) => {
                let parked = slot_holes(&entry.slot);
                if !parked.contains(hole) {
                    return Err(CheckoutError::WrongHole {
                        session: id,
                        attempted: hole.clone(),
                        parked,
                    });
                }
            }
            CheckoutRequest::Child if matches!(entry.slot, Slot::Idle(_)) => {
                return Err(CheckoutError::NotSuspended(id));
            }
            CheckoutRequest::Child => {}
        }
        let holes = slot_holes(&entry.slot);
        let machine = take_machine(&mut entry.slot, holes.clone());
        Ok(Checkout {
            registry: self,
            id,
            epoch: entry.epoch,
            machine: Some(machine),
            holes,
        })
    }

    /// Settle a checked-out machine with its post-turn parked hole set under
    /// the lock. An empty set restores `Idle`. A stale epoch (the entry was
    /// removed or replaced while this checkout was outstanding) drops the
    /// machine instead of writing it back.
    fn restore_suspended(&self, id: SessionId, epoch: u64, machine: Box<M>, holes: Vec<H>) {
        let mut stale_machine = None;
        let mut slots = self.slots.lock();
        let availability = match slots.get_mut(&id) {
            Some(entry) if entry.epoch == epoch => {
                entry.slot = if holes.is_empty() {
                    Slot::Idle(machine)
                } else {
                    Slot::Suspended { machine, holes }
                };
                Some(std::sync::Arc::clone(&entry.availability))
            }
            _ => {
                stale_machine = Some(machine);
                None
            }
        };
        drop(slots);
        // Machine destruction may reenter the registry through resource cleanup.
        drop(stale_machine);
        if let Some(availability) = availability {
            availability.changed.notify_one();
        }
    }

    /// Settle a checked-out machine as `Wedged{since}` — the turn never gave
    /// the machine back (it was moved onto a blocking task that outran its
    /// abort grace or crashed), so there is nothing to restore; this keeps
    /// the reason visible until a reaper/`remove` reclaims the slot. Same
    /// stale-epoch drop rule as [`Self::restore_suspended`] (there is no
    /// machine to drop here — a stale mark is simply a no-op on the entry).
    fn mark_wedged(&self, id: SessionId, epoch: u64, since: Instant) {
        let mut slots = self.slots.lock();
        let availability = slots
            .get_mut(&id)
            .filter(|entry| entry.epoch == epoch)
            .map(|entry| {
                entry.slot = Slot::Wedged { since };
                std::sync::Arc::clone(&entry.availability)
            });
        drop(slots);
        if let Some(availability) = availability {
            availability.changed.notify_waiters();
        }
    }
}

/// The parked holes a present-machine slot carries (`Idle` → none).
fn slot_holes<M, H: Clone>(slot: &Slot<M, H>) -> Vec<H> {
    match slot {
        Slot::Idle(_) => Vec::new(),
        Slot::Suspended { holes, .. } => holes.clone(),
        Slot::Running { .. } | Slot::Wedged { .. } => {
            unreachable!("caller matched a present-machine slot")
        }
    }
}

/// Move the machine out of a present-machine slot, leaving `Running{holes}`.
fn take_machine<M, H>(slot: &mut Slot<M, H>, holes: Vec<H>) -> Box<M> {
    match std::mem::replace(slot, Slot::Running { holes }) {
        Slot::Idle(machine) => machine,
        Slot::Suspended { machine, .. } => machine,
        Slot::Running { .. } | Slot::Wedged { .. } => {
            unreachable!("caller matched a present-machine slot")
        }
    }
}

/// RAII proof that a session's machine is OUT on a turn (`Slot::Running`).
/// Owns the machine for the turn; explicit restoration consumes this guard
/// through [`Self::restore_suspended`].
///
/// Dropping a checkout restores the machine and its original parked holes
/// unless an explicit settlement consumes the guard. Detached work consumes
/// the checkout through [`Self::into_parts`] and settles its owned receipt.
#[must_use = "a checkout owns machine custody until restored or explicitly settled"]
pub struct Checkout<'r, M, H: Clone + PartialEq + std::fmt::Debug> {
    registry: &'r SessionRegistry<M, H>,
    id: SessionId,
    epoch: u64,
    machine: Option<Box<M>>,
    /// The parked holes carried OUT with the machine — what the panic-safety
    /// `Drop` restores (an unwound turn must not lose the session's parked
    /// frames; they are still rooted in the machine's continuation
    /// registry).
    holes: Vec<H>,
}

// Settlement consumes the checkout. Cloning ownership would allow the same
// epoch to be settled twice; the representative types catch blanket derives.
static_assertions::assert_not_impl_any!(Checkout<'static, (), ()>: Clone, Copy);

impl<M, H: Clone + PartialEq + std::fmt::Debug> Checkout<'_, M, H> {
    /// The session id this checkout is for.
    pub fn session_id(&self) -> SessionId {
        self.id
    }

    /// The parked holes this checkout found when it took the machine out
    /// (i.e. the slot's state BEFORE this checkout — empty means it was
    /// `Idle`). Read-only: a caller whose own admission policy is stricter
    /// than the registry's (e.g. "refuse a fresh run over a suspended
    /// session", which `checkout_run` itself does not enforce) reads this to
    /// decide whether to hand the machine straight back via
    /// [`Self::restore_suspended`] instead of running a turn on it.
    pub fn holes_at_checkout(&self) -> &[H] {
        &self.holes
    }

    /// Borrow the checked-out machine for the turn.
    pub fn machine(&mut self) -> &mut M {
        #[allow(clippy::expect_used, reason = "machine present until settled")]
        self.machine
            .as_mut()
            .expect("machine present until settled")
    }

    /// Split boxed machine ownership from an owned settlement receipt so a
    /// detached task can settle the turn through a fresh registry borrow.
    pub fn into_parts(mut self) -> (Box<M>, CheckoutReceipt) {
        #[allow(clippy::expect_used, reason = "machine present until settled")]
        let machine = self.machine.take().expect("machine present until settled");
        let receipt = CheckoutReceipt {
            id: self.id,
            epoch: Some(self.epoch),
        };
        (machine, receipt)
    }
}

impl<M, H: Clone + PartialEq + std::fmt::Debug> Checkout<'_, M, H> {
    /// Restore the machine with its post-turn parked hole set — pass the
    /// session's OWN reported holes, never a guess from the turn's domain
    /// result. An empty set restores `Idle`.
    pub fn restore_suspended(mut self, holes: Vec<H>) {
        #[allow(clippy::expect_used, reason = "machine present until settled")]
        let machine = self.machine.take().expect("machine present until settled");
        self.registry
            .restore_suspended(self.id, self.epoch, machine, holes);
    }
}

/// Panic safety net: if a `Checkout` is dropped while it still owns the
/// machine (an explicit settlement never ran — e.g. a panic unwound through
/// the turn between checkout and settle), restore it with the hole set it
/// CARRIED OUT rather than leaving the slot `Running` forever — or silently
/// dropping parked frames to a bare `Idle`.
///
/// [`Checkout::into_parts`] consumes this guard and transfers settlement to
/// an owned [`CheckoutReceipt`]. Its detached owner must settle explicitly;
/// the consumed checkout has no machine left for this safety net to restore.
impl<M, H: Clone + PartialEq + std::fmt::Debug> Drop for Checkout<'_, M, H> {
    fn drop(&mut self) {
        if let Some(machine) = self.machine.take() {
            self.registry.restore_suspended(
                self.id,
                self.epoch,
                machine,
                std::mem::take(&mut self.holes),
            );
        }
    }
}

/// Owned, lifetime-free proof that a session machine is checked out.
///
/// [`Checkout::into_parts`] returns this when work must outlive the borrowed
/// checkout. It must be settled exactly once through the registry. A receipt
/// cannot restore on drop because it does not own the machine; an unconsumed
/// receipt is reported loudly in debug builds.
#[must_use = "a checkout receipt must be settled, or the session is left Running forever"]
pub struct CheckoutReceipt {
    id: SessionId,
    epoch: Option<u64>,
}

impl CheckoutReceipt {
    /// The session id this receipt is for.
    pub fn session_id(&self) -> SessionId {
        self.id
    }

    /// Consume the receipt and return its fencing epoch.
    fn into_epoch(mut self) -> u64 {
        #[allow(
            clippy::expect_used,
            reason = "CheckoutReceipt always holds an epoch until into_epoch consumes it"
        )]
        self.epoch
            .take()
            .expect("CheckoutReceipt always holds an epoch until into_epoch consumes it")
    }
}

impl Drop for CheckoutReceipt {
    fn drop(&mut self) {
        let Some(epoch) = self.epoch else { return };
        let detail = format!(
            "CheckoutReceipt dropped without being consumed — session {}'s epoch {epoch} \
             checkout was never settled (no settle_suspended/settle_wedged). The registry \
             entry this checkout came from is left stuck Running: no future checkout can \
             check the session back out.",
            self.id
        );
        // Preserve the original diagnosis if another failure is unwinding.
        if std::thread::panicking() {
            tracing::error!("{detail} (reported during an active unwind, so not raised)");
            return;
        }
        debug_assert!(false, "{}", detail);
    }
}

// A clone would permit two settlements for one checkout.
static_assertions::assert_not_impl_any!(CheckoutReceipt: Clone, Copy);

impl<M, H: Clone + PartialEq + std::fmt::Debug> SessionRegistry<M, H> {
    /// Settle an OWNED [`CheckoutReceipt`] (from [`Checkout::into_parts`])
    /// with its post-turn parked hole set — the SAME settlement as
    /// [`Checkout::restore_suspended`], reachable without the borrowed
    /// `Checkout` still in hand.
    pub fn settle_suspended(&self, receipt: CheckoutReceipt, machine: Box<M>, holes: Vec<H>) {
        let id = receipt.session_id();
        self.restore_suspended(id, receipt.into_epoch(), machine, holes);
    }

    /// Settle an owned [`CheckoutReceipt`] as `Wedged{since}` when detached
    /// execution cannot return its machine. A stale epoch leaves the current
    /// entry untouched.
    pub fn settle_wedged(&self, receipt: CheckoutReceipt, since: Instant) {
        let id = receipt.session_id();
        self.mark_wedged(id, receipt.into_epoch(), since);
    }

    /// Settle an OWNED [`CheckoutReceipt`] by REMOVING the entry outright —
    /// for a caller with nothing worth restoring and no reason to keep a
    /// `Wedged` placeholder visible (e.g. an abort that unexpectedly
    /// re-suspended, with no caller left waiting on that hole). Same epoch
    /// guard as every other settlement: a stale receipt (the entry was
    /// already replaced or removed) removes nothing. `reason` is recorded in
    /// the tombstone ring for later checkouts (see [`Self::remove`]).
    pub fn settle_retire(&self, receipt: CheckoutReceipt, reason: impl Into<String>) {
        let id = receipt.session_id();
        let epoch = receipt.into_epoch();
        let mut slots = self.slots.lock();
        let removed = if slots.get(&id).is_some_and(|entry| entry.epoch == epoch) {
            let removed = slots.remove(&id);
            self.tombstone(id, reason.into());
            removed
        } else {
            None
        };
        drop(slots);
        if let Some(removed) = removed {
            removed.availability.changed.notify_waiters();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fresh_session_id_does_not_repeat_across_a_small_batch() {
        let ids: std::collections::HashSet<_> = (0..64).map(|_| fresh_session_id()).collect();
        assert_eq!(ids.len(), 64);
    }

    /// A trivial stand-in for the machine handle `M` — the registry is pure
    /// lifecycle bookkeeping, so a counter is enough to exercise the
    /// transitions without a real JIT machine.
    #[derive(Debug, PartialEq, Eq)]
    struct FakeMachine {
        turns: u32,
    }

    #[derive(Debug, Clone, PartialEq, Eq)]
    struct Hole(&'static str);

    struct DropObservedMachine {
        registry: std::sync::Weak<SessionRegistry<Self, Hole>>,
        drops: std::sync::Arc<Mutex<Vec<bool>>>,
        turns: u32,
    }

    impl Drop for DropObservedMachine {
        fn drop(&mut self) {
            let unlocked = self
                .registry
                .upgrade()
                .is_some_and(|registry| registry.slots.try_lock().is_some());
            self.drops.lock().push(unlocked);
        }
    }

    fn drop_observed_machine(
        registry: &std::sync::Arc<SessionRegistry<DropObservedMachine, Hole>>,
        drops: &std::sync::Arc<Mutex<Vec<bool>>>,
        turns: u32,
    ) -> Box<DropObservedMachine> {
        Box::new(DropObservedMachine {
            registry: std::sync::Arc::downgrade(registry),
            drops: std::sync::Arc::clone(drops),
            turns,
        })
    }

    #[test]
    fn stale_restore_after_removal_drops_machine_once_outside_slots_lock() {
        let registry = std::sync::Arc::new(SessionRegistry::new());
        let drops = std::sync::Arc::new(Mutex::new(Vec::new()));
        let id = SessionId(54);
        registry.insert_idle(id, drop_observed_machine(&registry, &drops, 1));
        let checkout = registry.checkout_run(id).unwrap();
        drop(registry.remove(id, "test retirement").unwrap());
        assert!(drops.lock().is_empty());

        checkout.restore_suspended(vec![Hole("stale")]);

        assert_eq!(&*drops.lock(), &[true], "drop must acquire the slots lock");
        assert_eq!(registry.kind(id), None, "stale restore cannot resurrect");
        drop(registry);
        assert_eq!(drops.lock().len(), 1);
    }

    #[test]
    fn stale_settlement_after_replacement_drops_once_without_touching_successor() {
        let registry = std::sync::Arc::new(SessionRegistry::new());
        let stale_drops = std::sync::Arc::new(Mutex::new(Vec::new()));
        let successor_drops = std::sync::Arc::new(Mutex::new(Vec::new()));
        let id = SessionId(55);
        registry.insert_idle(id, drop_observed_machine(&registry, &stale_drops, 1));
        let (machine, receipt) = registry.checkout_run(id).unwrap().into_parts();
        drop(registry.insert_idle(id, drop_observed_machine(&registry, &successor_drops, 99)));

        registry.settle_suspended(receipt, machine, Vec::new());

        assert_eq!(&*stale_drops.lock(), &[true]);
        assert!(successor_drops.lock().is_empty());
        assert_eq!(registry.kind(id), Some(SlotKind::Idle));
        assert_eq!(registry.peek(id, |machine| machine.turns), Some(99));
        drop(registry.remove(id, "test teardown").unwrap());
        assert_eq!(&*successor_drops.lock(), &[true]);
        drop(registry);
        assert_eq!(stale_drops.lock().len(), 1);
        assert_eq!(successor_drops.lock().len(), 1);
    }

    #[test]
    fn matching_restore_retains_machine_until_removed() {
        for holes in [Vec::new(), vec![Hole("retained")]] {
            let registry = std::sync::Arc::new(SessionRegistry::new());
            let drops = std::sync::Arc::new(Mutex::new(Vec::new()));
            let id = SessionId(56);
            registry.insert_idle(id, drop_observed_machine(&registry, &drops, 7));
            registry
                .checkout_run(id)
                .unwrap()
                .restore_suspended(holes.clone());

            assert!(drops.lock().is_empty());
            assert_eq!(registry.peek(id, |machine| machine.turns), Some(7));
            let checkout = registry.checkout_run(id).unwrap();
            assert_eq!(checkout.holes_at_checkout(), holes);
            drop(checkout);
            assert!(drops.lock().is_empty());
            drop(registry.remove(id, "test teardown").unwrap());
            assert_eq!(&*drops.lock(), &[true]);
            drop(registry);
            assert_eq!(drops.lock().len(), 1);
        }
    }

    fn err<M, H: Clone + PartialEq + std::fmt::Debug>(
        r: Result<Checkout<'_, M, H>, CheckoutError<H>>,
    ) -> CheckoutError<H> {
        match r {
            Ok(_) => panic!("expected a checkout error, got an Ok(Checkout)"),
            Err(e) => e,
        }
    }

    fn is_idle<M, H>(reg: &SessionRegistry<M, H>, id: SessionId) -> bool {
        matches!(
            reg.slots.lock().get(&id),
            Some(Entry {
                slot: Slot::Idle(_),
                ..
            })
        )
    }

    #[tokio::test]
    async fn removal_observation_requires_a_live_entry_and_catches_removal_before_wait() {
        let reg = SessionRegistry::<FakeMachine, Hole>::new();
        let id = SessionId(50);
        assert!(matches!(
            reg.observe_removal(id),
            Err(SessionObservationError(observed)) if observed == id
        ));

        reg.insert_idle(id, Box::new(FakeMachine { turns: 0 }));
        let mut observer = reg.observe_removal(id).unwrap();
        reg.remove(id, "test retirement").unwrap();
        assert_eq!(
            observer.wait(std::time::Duration::from_secs(1)).await,
            SessionRemovalWait::Removed,
            "observation is issued against the live epoch and remains valid after removal"
        );
    }

    #[tokio::test]
    async fn removal_observers_are_independent_and_cancellation_does_not_own_cleanup() {
        let reg = SessionRegistry::<FakeMachine, Hole>::new();
        let id = SessionId(51);
        reg.insert_idle(id, Box::new(FakeMachine { turns: 0 }));
        let cancelled = reg.observe_removal(id).unwrap();
        let mut retained = reg.observe_removal(id).unwrap();
        let mut cancelled = cancelled;
        let mut cancelled_waiter = Box::pin(cancelled.wait(std::time::Duration::from_secs(30)));
        assert!(poll_pending(cancelled_waiter.as_mut()));
        drop(cancelled_waiter);
        let (outcome, ()) = tokio::join!(retained.wait(std::time::Duration::from_secs(1)), async {
            tokio::task::yield_now().await;
            reg.remove(id, "test retirement").unwrap();
        },);
        assert_eq!(
            outcome,
            SessionRemovalWait::Removed,
            "cancelling one observer leaves registry removal and other observers intact"
        );
    }

    #[tokio::test]
    async fn removal_observation_timeout_is_nonterminal_and_can_be_waited_again() {
        let reg = SessionRegistry::<FakeMachine, Hole>::new();
        let id = SessionId(52);
        reg.insert_idle(id, Box::new(FakeMachine { turns: 0 }));
        let mut observer = reg.observe_removal(id).unwrap();
        assert_eq!(
            observer.wait(std::time::Duration::ZERO).await,
            SessionRemovalWait::TimedOut
        );
        assert_eq!(reg.kind(id), Some(SlotKind::Idle));
        reg.remove(id, "test retirement").unwrap();
        assert_eq!(
            observer.wait(std::time::Duration::from_secs(1)).await,
            SessionRemovalWait::Removed
        );
    }

    #[tokio::test]
    async fn removal_observation_distinguishes_replacement_and_fences_stale_settlement() {
        let reg = SessionRegistry::<FakeMachine, Hole>::new();
        let id = SessionId(53);
        reg.insert_idle(id, Box::new(FakeMachine { turns: 1 }));
        let mut observer = reg.observe_removal(id).unwrap();
        let (stale_machine, stale_receipt) = reg.checkout_run(id).unwrap().into_parts();
        reg.insert_idle(id, Box::new(FakeMachine { turns: 99 }));
        assert!(matches!(
            observer.wait(std::time::Duration::from_secs(1)).await,
            SessionRemovalWait::Replaced { .. }
        ));

        reg.settle_suspended(stale_receipt, stale_machine, Vec::new());
        assert_eq!(
            reg.peek(id, |machine| machine.turns),
            Some(99),
            "settling the observed stale epoch cannot overwrite its replacement"
        );
    }

    #[test]
    fn large_machine_custody_stays_off_the_checkout_stack() {
        type LargeMachine = [u8; 64 * 1024];
        assert_eq!(
            std::mem::size_of::<Slot<LargeMachine, Hole>>(),
            std::mem::size_of::<Slot<u8, Hole>>()
        );
        assert_eq!(
            std::mem::size_of::<Checkout<'_, LargeMachine, Hole>>(),
            std::mem::size_of::<Checkout<'_, u8, Hole>>()
        );
        let registry: SessionRegistry<LargeMachine, Hole> = SessionRegistry::new();
        let id = SessionId(99);
        registry.insert_idle(id, Box::new([7; 64 * 1024]));
        let original = registry
            .peek(id, |machine| machine.as_ptr() as usize)
            .unwrap();
        std::thread::Builder::new()
            .stack_size(64 * 1024)
            .spawn(move || {
                let mut checkout = registry.checkout_run(id).unwrap();
                assert_eq!(checkout.machine().as_ptr() as usize, original);
                checkout.machine()[0] = 9;
                checkout.restore_suspended(vec![Hole("large")]);

                let checkout = registry.checkout_resume(id, &Hole("large")).unwrap();
                assert_eq!(checkout.holes_at_checkout(), &[Hole("large")]);
                let (mut machine, receipt) = checkout.into_parts();
                assert_eq!(machine.as_ptr() as usize, original);
                assert_eq!(machine[0], 9);
                assert_eq!(registry.kind(id), Some(SlotKind::Running));
                machine[1] = 11;
                registry.settle_suspended(receipt, machine, vec![Hole("large")]);
                // RAII settlement also preserves the same allocation and parked holes.
                let mut checkout = registry.checkout_child(id).unwrap();
                assert_eq!(checkout.holes_at_checkout(), &[Hole("large")]);
                assert_eq!(checkout.machine().as_ptr() as usize, original);
                assert_eq!(&checkout.machine()[..2], &[9, 11]);
                drop(checkout);
                assert_eq!(registry.kind(id), Some(SlotKind::Suspended));
                assert_eq!(
                    registry.peek(id, |machine| machine.as_ptr() as usize),
                    Some(original)
                );
                let checkout = registry.checkout_resume(id, &Hole("large")).unwrap();
                assert_eq!(checkout.holes_at_checkout(), &[Hole("large")]);
                drop(checkout);
                assert!(registry.remove(id, "test teardown").is_some());
            })
            .unwrap()
            .join()
            .unwrap();
    }

    /// The collision refusal must happen BEFORE any registry mutation, not
    /// after a replace-then-report: `insert_idle`'s "previous entry" return
    /// value tells the caller a collision happened only once the collision
    /// has already overwritten the entry, which is exactly the defect
    /// `try_insert_idle` exists to not have.
    #[test]
    fn try_insert_idle_refuses_a_collision_without_touching_the_existing_entry() {
        let reg: SessionRegistry<FakeMachine, Hole> = SessionRegistry::new();
        let id = SessionId(42);
        reg.insert_idle(id, Box::new(FakeMachine { turns: 1 }));

        let refused = reg.try_insert_idle(id, Box::new(FakeMachine { turns: 99 }));
        assert!(
            refused.is_err(),
            "a second insert at the same id must be refused"
        );
        let handed_back = refused.err().unwrap();
        assert_eq!(
            *handed_back,
            FakeMachine { turns: 99 },
            "the refused machine is handed back to the caller, not dropped silently"
        );
        assert_eq!(
            reg.peek(id, |machine| machine.turns),
            Some(1),
            "the original entry must be exactly what it was before the refused insert \
             — never replaced, not even transiently"
        );
        assert!(is_idle(&reg, id));
    }

    #[test]
    fn try_insert_idle_succeeds_into_a_vacant_id() {
        let reg: SessionRegistry<FakeMachine, Hole> = SessionRegistry::new();
        let id = SessionId(43);
        assert!(reg
            .try_insert_idle(id, Box::new(FakeMachine { turns: 5 }))
            .is_ok());
        assert_eq!(reg.peek(id, |machine| machine.turns), Some(5));
    }

    #[test]
    fn idle_run_completes_back_to_idle() {
        let reg: SessionRegistry<FakeMachine, Hole> = SessionRegistry::new();
        let id = SessionId(1);
        reg.insert_idle(id, Box::new(FakeMachine { turns: 0 }));
        assert!(is_idle(&reg, id));

        let mut co = reg.checkout_run(id).expect("idle → run");
        assert!(!is_idle(&reg, id));
        assert_eq!(err(reg.checkout_run(id)), CheckoutError::Running(id));
        co.machine().turns += 1;
        co.restore_suspended(Vec::new());

        assert!(is_idle(&reg, id));
        let mut co = reg.checkout_run(id).expect("idle again");
        assert_eq!(co.machine().turns, 1);
        co.restore_suspended(Vec::new());
    }

    #[test]
    fn multi_hole_any_order_resume_and_run_over_parked() {
        let reg: SessionRegistry<FakeMachine, Hole> = SessionRegistry::new();
        let id = SessionId(2);
        reg.insert_idle(id, Box::new(FakeMachine { turns: 0 }));

        let co = reg.checkout_run(id).expect("idle → run");
        co.restore_suspended(vec![Hole("h1")]);

        let co = reg.checkout_run(id).expect("run over parked frame");
        co.restore_suspended(vec![Hole("h1"), Hole("h2")]);

        let co = reg
            .checkout_resume(id, &Hole("h1"))
            .expect("older hole is a member");
        co.restore_suspended(vec![Hole("h2")]);

        let co = reg.checkout_resume(id, &Hole("h2")).expect("newer");
        co.restore_suspended(Vec::new());
        assert!(is_idle(&reg, id));
    }

    #[test]
    fn resume_on_non_member_hole_is_wrong_hole_and_consumes_nothing() {
        let reg: SessionRegistry<FakeMachine, Hole> = SessionRegistry::new();
        let id = SessionId(3);
        reg.insert_idle(id, Box::new(FakeMachine { turns: 0 }));
        let co = reg.checkout_run(id).expect("idle → run");
        co.restore_suspended(vec![Hole("h1")]);

        assert_eq!(
            err(reg.checkout_resume(id, &Hole("h9"))),
            CheckoutError::WrongHole {
                session: id,
                attempted: Hole("h9"),
                parked: vec![Hole("h1")],
            }
        );
    }

    #[test]
    fn unknown_session_is_unknown() {
        let reg: SessionRegistry<FakeMachine, Hole> = SessionRegistry::new();
        assert_eq!(
            err(reg.checkout_run(SessionId(9))),
            CheckoutError::Unknown(SessionId(9))
        );
    }

    #[test]
    fn retired_session_reports_why_it_ended() {
        let reg: SessionRegistry<FakeMachine, Hole> = SessionRegistry::new();
        let id = SessionId(50);
        reg.insert_idle(id, Box::new(FakeMachine { turns: 0 }));
        let co = reg.checkout_run(id).expect("idle -> run");
        let (machine, receipt) = co.into_parts();
        drop(machine);
        reg.settle_retire(receipt, "machine became unavailable after a runtime fault");

        assert_eq!(
            err(reg.checkout_run(id)),
            CheckoutError::Retired {
                session: id,
                reason: "machine became unavailable after a runtime fault".to_string(),
            }
        );
    }

    #[test]
    fn remove_tombstones_the_reason() {
        let reg: SessionRegistry<FakeMachine, Hole> = SessionRegistry::new();
        let id = SessionId(51);
        reg.insert_idle(id, Box::new(FakeMachine { turns: 0 }));
        reg.remove(id, "operator teardown: environment reset");

        assert_eq!(
            err(reg.checkout_run(id)),
            CheckoutError::Retired {
                session: id,
                reason: "operator teardown: environment reset".to_string(),
            }
        );
    }

    #[test]
    fn never_seen_session_is_unknown_not_retired() {
        let reg: SessionRegistry<FakeMachine, Hole> = SessionRegistry::new();
        assert_eq!(
            err(reg.checkout_run(SessionId(53))),
            CheckoutError::Unknown(SessionId(53))
        );
    }

    #[test]
    fn tombstone_ring_evicts_the_oldest_reason_once_bound_is_reached() {
        let reg: SessionRegistry<FakeMachine, Hole> = SessionRegistry::new();
        let first = SessionId(1000);
        reg.insert_idle(first, Box::new(FakeMachine { turns: 0 }));
        reg.remove(first, "the first retirement, about to age out");

        // Fill the ring past its bound with fresh retirements.
        for offset in 1..=TOMBSTONE_CAPACITY {
            let id = SessionId(1000 + offset as u64);
            reg.insert_idle(id, Box::new(FakeMachine { turns: 0 }));
            reg.remove(id, format!("retirement {offset}"));
        }

        // The oldest tombstone (`first`) has been evicted: back to Unknown.
        assert_eq!(err(reg.checkout_run(first)), CheckoutError::Unknown(first));

        // The most recent retirement is still remembered.
        let last = SessionId(1000 + TOMBSTONE_CAPACITY as u64);
        assert_eq!(
            err(reg.checkout_run(last)),
            CheckoutError::Retired {
                session: last,
                reason: format!("retirement {TOMBSTONE_CAPACITY}"),
            }
        );
    }

    #[test]
    fn child_checkout_on_idle_is_not_suspended() {
        let reg: SessionRegistry<FakeMachine, Hole> = SessionRegistry::new();
        let id = SessionId(6);
        reg.insert_idle(id, Box::new(FakeMachine { turns: 0 }));
        assert_eq!(err(reg.checkout_child(id)), CheckoutError::NotSuspended(id));
    }

    #[test]
    fn dropping_a_checkout_restores_the_carried_hole_set() {
        let reg: SessionRegistry<FakeMachine, Hole> = SessionRegistry::new();
        let id = SessionId(11);
        reg.insert_idle(id, Box::new(FakeMachine { turns: 0 }));

        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut co = reg.checkout_run(id).expect("idle -> run");
            co.machine().turns += 1;
            panic!("simulated turn panic between checkout and restore");
        }));
        assert!(result.is_err());
        assert!(is_idle(&reg, id));

        let co = reg.checkout_run(id).expect("run");
        co.restore_suspended(vec![Hole("h1")]);
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _co = reg.checkout_run(id).expect("run over parked");
            panic!("simulated panic with a parked hole carried out");
        }));
        assert!(result.is_err());
        let mut co = reg
            .checkout_resume(id, &Hole("h1"))
            .expect("the parked hole is still resumable after the panic");
        assert_eq!(co.machine().turns, 1);
        co.restore_suspended(Vec::new());
    }

    /// THE EPOCH GUARD — a stale checkout must not resurrect a session that
    /// was removed while it was still checked out.
    #[test]
    fn a_stale_checkout_cannot_resurrect_a_removed_entry() {
        let reg: SessionRegistry<FakeMachine, Hole> = SessionRegistry::new();
        let id = SessionId(20);
        reg.insert_idle(id, Box::new(FakeMachine { turns: 0 }));
        let co = reg.checkout_run(id).expect("idle -> run");

        // The entry is removed while `co` is still outstanding (e.g. a
        // concurrent terminate/reset).
        reg.remove(id, "test teardown");
        assert!(reg.peek(id, |_| ()).is_none());

        // The stale checkout's restore must not bring it back.
        co.restore_suspended(Vec::new());
        assert!(
            reg.peek(id, |_| ()).is_none(),
            "a stale restore must not resurrect a removed entry"
        );
    }

    /// A stale checkout must not clobber a FRESH entry either, if the same id
    /// were ever reinstalled (never happens in practice — ids are minted
    /// monotonically — but the epoch guard does not rely on that).
    #[test]
    fn a_stale_checkout_cannot_clobber_a_reinstalled_entry() {
        let reg: SessionRegistry<FakeMachine, Hole> = SessionRegistry::new();
        let id = SessionId(21);
        reg.insert_idle(id, Box::new(FakeMachine { turns: 1 }));
        let stale = reg.checkout_run(id).expect("idle -> run");

        reg.remove(id, "test teardown");
        reg.insert_idle(id, Box::new(FakeMachine { turns: 2 }));

        stale.restore_suspended(Vec::new());
        let mut co = reg
            .checkout_run(id)
            .expect("the fresh entry is still checkoutable");
        assert_eq!(
            co.machine().turns,
            2,
            "the stale checkout must not have overwritten the fresh entry"
        );
        co.restore_suspended(Vec::new());
    }

    /// A [`CheckoutReceipt`] settles the SAME entry a borrowed `Checkout`
    /// would, and honors the same epoch guard — the shape a detached
    /// `tokio::spawn`'d settlement (REPL's `drive`) actually uses.
    #[test]
    fn receipt_settles_like_a_checkout_and_respects_the_epoch_guard() {
        let reg: SessionRegistry<FakeMachine, Hole> = SessionRegistry::new();
        let id = SessionId(40);
        reg.insert_idle(id, Box::new(FakeMachine { turns: 0 }));

        let co = reg.checkout_run(id).expect("idle -> run");
        let (mut machine, receipt) = co.into_parts();
        assert_eq!(receipt.session_id(), id);
        machine.turns += 1;
        reg.settle_suspended(receipt, machine, vec![Hole("h1")]);

        let mut co = reg.checkout_resume(id, &Hole("h1")).expect("resume");
        assert_eq!(co.machine().turns, 1);
        let (machine, receipt) = co.into_parts();
        reg.settle_wedged(receipt, Instant::now());

        assert!(matches!(
            err(reg.checkout_run(id)),
            CheckoutError::Terminal { session, .. } if session == id
        ));
        let _ = machine;

        // A stale receipt from BEFORE a remove+reinstall must not resurrect
        // or clobber — same epoch guard as a borrowed `Checkout`.
        reg.remove(id, "test teardown");
        reg.insert_idle(id, Box::new(FakeMachine { turns: 9 }));
        let stale_co = reg.checkout_run(id).expect("fresh entry checkoutable");
        let (stale_machine, stale_receipt) = stale_co.into_parts();
        reg.remove(id, "test teardown");
        reg.insert_idle(id, Box::new(FakeMachine { turns: 99 }));
        reg.settle_suspended(stale_receipt, stale_machine, Vec::new());
        let mut co = reg.checkout_run(id).expect("the fresh entry survives");
        assert_eq!(co.machine().turns, 99);
        co.restore_suspended(Vec::new());
    }

    #[test]
    fn wedged_refuses_every_checkout_until_removed() {
        let reg: SessionRegistry<FakeMachine, Hole> = SessionRegistry::new();
        let id = SessionId(30);
        reg.insert_idle(id, Box::new(FakeMachine { turns: 0 }));
        let co = reg.checkout_run(id).expect("idle -> run");
        let (machine, receipt) = co.into_parts();
        drop(machine);
        reg.settle_wedged(receipt, Instant::now());

        assert!(matches!(
            err(reg.checkout_run(id)),
            CheckoutError::Terminal { session, .. } if session == id
        ));
        assert_eq!(reg.label(id), Some("wedged (a turn timed out)".to_string()));

        reg.remove(id, "test teardown");
        reg.insert_idle(id, Box::new(FakeMachine { turns: 0 }));
        assert!(is_idle(&reg, id), "reinstalling reclaims the slot");
    }

    #[tokio::test]
    async fn waiting_checkout_wakes_when_the_running_owner_settles() {
        let reg: std::sync::Arc<SessionRegistry<FakeMachine, Hole>> =
            std::sync::Arc::new(SessionRegistry::new());
        let id = SessionId(31);
        reg.insert_idle(id, Box::new(FakeMachine { turns: 7 }));
        let running = reg.checkout_run(id).expect("first owner");

        let waiter_registry = std::sync::Arc::clone(&reg);
        let waiter = tokio::spawn(async move {
            let mut checkout = waiter_registry
                .checkout_wait(id, CheckoutRequest::Run, std::time::Duration::from_secs(1))
                .await
                .expect("settlement wakes the waiter");
            assert_eq!(checkout.machine().turns, 7);
            checkout.restore_suspended(Vec::new());
        });

        tokio::task::yield_now().await;
        running.restore_suspended(Vec::new());
        waiter.await.expect("waiter task");
    }

    #[tokio::test]
    async fn waiting_checkouts_are_fifo_within_one_session() {
        let reg: std::sync::Arc<SessionRegistry<FakeMachine, Hole>> =
            std::sync::Arc::new(SessionRegistry::new());
        let order = std::sync::Arc::new(parking_lot::Mutex::new(Vec::new()));
        let id = SessionId(33);
        reg.insert_idle(id, Box::new(FakeMachine { turns: 0 }));
        let running = reg.checkout_run(id).expect("hold the machine");

        let mut waiters = Vec::new();
        for ordinal in 0..3 {
            let waiter_registry = std::sync::Arc::clone(&reg);
            let observed = std::sync::Arc::clone(&order);
            waiters.push(tokio::spawn(async move {
                let checkout = waiter_registry
                    .checkout_wait(id, CheckoutRequest::Run, std::time::Duration::from_secs(1))
                    .await
                    .expect("FIFO waiter acquires");
                observed.lock().push(ordinal);
                checkout.restore_suspended(Vec::new());
            }));
            tokio::task::yield_now().await;
        }

        running.restore_suspended(Vec::new());
        for waiter in waiters {
            waiter.await.expect("waiter task");
        }
        assert_eq!(*order.lock(), vec![0, 1, 2]);
    }

    #[tokio::test]
    async fn settlement_wakes_only_the_matching_sessions_queue() {
        let reg: std::sync::Arc<SessionRegistry<FakeMachine, Hole>> =
            std::sync::Arc::new(SessionRegistry::new());
        let first = SessionId(34);
        let second = SessionId(35);
        reg.insert_idle(first, Box::new(FakeMachine { turns: 0 }));
        reg.insert_idle(second, Box::new(FakeMachine { turns: 0 }));
        let first_running = reg.checkout_run(first).expect("hold first machine");
        let second_running = reg.checkout_run(second).expect("hold second machine");

        let first_registry = std::sync::Arc::clone(&reg);
        let first_waiter = tokio::spawn(async move {
            let checkout = first_registry
                .checkout_wait(
                    first,
                    CheckoutRequest::Run,
                    std::time::Duration::from_secs(1),
                )
                .await
                .expect("first waiter acquires");
            checkout.restore_suspended(Vec::new());
        });
        let second_registry = std::sync::Arc::clone(&reg);
        let second_waiter = tokio::spawn(async move {
            let checkout = second_registry
                .checkout_wait(
                    second,
                    CheckoutRequest::Run,
                    std::time::Duration::from_secs(1),
                )
                .await
                .expect("second waiter acquires");
            checkout.restore_suspended(Vec::new());
        });
        tokio::task::yield_now().await;

        first_running.restore_suspended(Vec::new());
        tokio::time::timeout(std::time::Duration::from_millis(250), first_waiter)
            .await
            .expect("first settlement wakes first waiter")
            .expect("first waiter task");
        assert!(
            !second_waiter.is_finished(),
            "a first-session settlement must not wake the second session"
        );
        second_running.restore_suspended(Vec::new());
        second_waiter.await.expect("second waiter task");
    }

    #[tokio::test]
    async fn waiting_checkout_reports_its_timeout_distinctly() {
        let reg: SessionRegistry<FakeMachine, Hole> = SessionRegistry::new();
        let id = SessionId(32);
        reg.insert_idle(id, Box::new(FakeMachine { turns: 0 }));
        let running = reg.checkout_run(id).expect("hold the machine");
        let waited = std::time::Duration::from_millis(1);

        let error = err(reg.checkout_wait(id, CheckoutRequest::Run, waited).await);
        assert_eq!(
            error,
            CheckoutError::WaitTimeout {
                session: id,
                waited
            }
        );
        running.restore_suspended(Vec::new());
    }

    #[tokio::test(start_paused = true)]
    async fn queued_checkout_survives_long_ownership_and_cancelled_waiters() {
        let reg = std::sync::Arc::new(SessionRegistry::<FakeMachine, Hole>::new());
        let id = SessionId(36);
        reg.insert_idle(id, Box::new(FakeMachine { turns: 0 }));
        let running = reg.checkout_run(id).unwrap();
        let first_registry = std::sync::Arc::clone(&reg);
        let first = tokio::spawn(async move {
            let checkout = first_registry
                .checkout_queued(id, CheckoutRequest::Run)
                .await
                .unwrap();
            checkout.restore_suspended(Vec::new());
        });
        tokio::task::yield_now().await;
        let second_registry = std::sync::Arc::clone(&reg);
        let second = tokio::spawn(async move {
            let checkout = second_registry
                .checkout_queued(id, CheckoutRequest::Run)
                .await
                .unwrap();
            checkout.restore_suspended(Vec::new());
        });
        tokio::task::yield_now().await;
        tokio::time::advance(std::time::Duration::from_secs(120)).await;
        assert!(!first.is_finished());
        assert!(!second.is_finished());
        first.abort();
        assert!(first.await.unwrap_err().is_cancelled());
        running.restore_suspended(Vec::new());
        tokio::time::timeout(std::time::Duration::from_secs(1), second)
            .await
            .expect("cancelled queue head must not strand its successor")
            .expect("queued checkout succeeds after settlement");
    }
    fn poll_pending<F: std::future::Future>(future: std::pin::Pin<&mut F>) -> bool {
        let mut context = std::task::Context::from_waker(std::task::Waker::noop());
        future.poll(&mut context).is_pending()
    }

    #[tokio::test]
    async fn admission_metadata_is_owned_only_by_live_entries_and_waiters() {
        let reg = SessionRegistry::<FakeMachine, Hole>::new();
        for ordinal in 0..1024 {
            let id = SessionId(1000 + ordinal);
            assert_eq!(
                err(reg.checkout_queued(id, CheckoutRequest::Run).await),
                CheckoutError::Unknown(id)
            );
            reg.insert_idle(id, Box::new(FakeMachine { turns: 0 }));
            let availability = std::sync::Arc::downgrade(&reg.slots.lock()[&id].availability);
            reg.remove(id, "churn").unwrap();
            assert!(availability.upgrade().is_none());
        }
        assert!(reg.slots.lock().is_empty());
        assert_eq!(reg.tombstones.lock().len(), TOMBSTONE_CAPACITY);
    }

    #[tokio::test]
    async fn retiring_wakes_queued_waiters_and_releases_their_admission_owner() {
        let reg = SessionRegistry::<FakeMachine, Hole>::new();
        let id = SessionId(40);
        reg.insert_idle(id, Box::new(FakeMachine { turns: 0 }));
        let availability = std::sync::Arc::downgrade(&reg.slots.lock()[&id].availability);
        let running = reg.checkout_run(id).unwrap();
        let (_machine, receipt) = running.into_parts();
        let first = reg.checkout_queued(id, CheckoutRequest::Run);
        let second = reg.checkout_queued(id, CheckoutRequest::Run);
        tokio::pin!(first, second);
        assert!(poll_pending(first.as_mut()));
        assert!(poll_pending(second.as_mut()));
        reg.settle_retire(receipt, "retired owner");
        assert!(matches!(err(first.await), CheckoutError::Retired { .. }));
        assert!(matches!(err(second.await), CheckoutError::Retired { .. }));
        // Completed futures no longer retain their admission Arc.
        assert!(availability.upgrade().is_none());
    }

    #[tokio::test]
    async fn removed_id_reuse_cannot_admit_waiters_from_the_previous_entry() {
        let reg = SessionRegistry::<FakeMachine, Hole>::new();
        let id = SessionId(41);
        reg.insert_idle(id, Box::new(FakeMachine { turns: 1 }));
        let running = reg.checkout_run(id).unwrap();
        let queued = reg.checkout_queued(id, CheckoutRequest::Run);
        tokio::pin!(queued);
        assert!(poll_pending(queued.as_mut()));
        reg.remove(id, "replace removed session").unwrap();
        reg.insert_idle(id, Box::new(FakeMachine { turns: 99 }));
        assert!(
            matches!(err(queued.await), CheckoutError::StaleAdmission { session, .. } if session == id)
        );
        drop(running);
        assert_eq!(reg.peek(id, |machine| machine.turns), Some(99));
    }

    #[tokio::test]
    async fn live_replacement_keeps_one_fifo_gate_and_fences_old_epoch_waiters() {
        let reg = SessionRegistry::<FakeMachine, Hole>::new();
        let id = SessionId(42);
        reg.insert_idle(id, Box::new(FakeMachine { turns: 1 }));
        let availability = std::sync::Arc::clone(&reg.slots.lock()[&id].availability);
        let running = reg.checkout_run(id).unwrap();
        let old_first = reg.checkout_queued(id, CheckoutRequest::Run);
        let old_second = reg.checkout_queued(id, CheckoutRequest::Run);
        tokio::pin!(old_first, old_second);
        assert!(poll_pending(old_first.as_mut()));
        assert!(poll_pending(old_second.as_mut()));
        reg.insert_idle(id, Box::new(FakeMachine { turns: 99 }));
        assert!(std::sync::Arc::ptr_eq(
            &availability,
            &reg.slots.lock()[&id].availability
        ));
        let new_first = reg.checkout_queued(id, CheckoutRequest::Run);
        let new_second = reg.checkout_queued(id, CheckoutRequest::Run);
        tokio::pin!(new_first, new_second);
        assert!(poll_pending(new_first.as_mut()));
        assert!(poll_pending(new_second.as_mut()));
        assert!(matches!(
            err(old_first.await),
            CheckoutError::StaleAdmission { .. }
        ));
        assert!(matches!(
            err(old_second.await),
            CheckoutError::StaleAdmission { .. }
        ));
        assert!(
            poll_pending(new_second.as_mut()),
            "second cannot bypass the first ticket"
        );
        let mut checkout = new_first.await.unwrap();
        assert_eq!(checkout.machine().turns, 99);
        assert!(
            poll_pending(new_second.as_mut()),
            "second waits for machine settlement"
        );
        checkout.restore_suspended(Vec::new());
        new_second.await.unwrap().restore_suspended(Vec::new());
        drop(running);
        assert_eq!(reg.peek(id, |machine| machine.turns), Some(99));
    }
}

#[cfg(test)]
#[path = "registry_properties.rs"]
mod properties;
