//! One compiled image, shared by every machine of a run that asks for it.
//!
//! `ImageRegistry` sits above [`super::machine::PreparedMachine`]: a
//! `PreparedEngine` (or any other caller minting a `PreparedMachine`) holds
//! an `Arc<ImageRegistry>` shared with every other machine of the same run,
//! looks a linked program up before compiling it, and installs whatever
//! comes back with [`super::machine::PreparedMachine::install_shared`]
//! instead of compiling its own copy. `CompiledProgram: Send + Sync` (see
//! its own `unsafe impl`) is what makes handing the same `Arc` to a machine
//! on another thread sound.
//!
//! The key is the validated program's structural `Hash` and `Eq`: it carries
//! target and declared import contracts, but excludes the linked snapshot's
//! mutable evaluatedness and generation. Linking still validates each snapshot
//! before lookup, and installation validates its machine-local handles. Native
//! compilation consumes only the prepared definitions. `HashMap` checks equality
//! even when hashes collide. The registry owns no image: installed machines,
//! parcels, and active compiles hold strong references. Access removes a dead
//! key immediately; an amortized sweep reclaims dead keys in other buckets.
//! Removing a pending entry delivers the winner directly to callers that
//! joined the same compile. Only those callers retain the handoff image.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError, Weak};
use std::time::Instant;

use tidepool_repr::execution_schema::{
    CertifiedGroup, CertifiedGroupCode, LinkedProgram, PackageGroupCode, PreparedProgram,
};

use tidepool_repr::native_code::{NativeCodeId, NativeCodeRef};

use super::{CompiledProgram, PreparedNativeCode};

/// Shared by every [`super::machine::PreparedMachine`] of one run. Cheap to
/// clone the `Arc` around; the registry itself owns a lock, not a checkout.
pub struct ImageRegistry {
    identity: u64,
    next_entry: AtomicU64,
    next_observation: AtomicU64,
    next_compile: AtomicU64,
    entries: Mutex<Entries>,
    /// Lifetime lookups that found an existing image. Never decremented.
    hits: AtomicU64,
    /// Lifetime unavailable lookups or admissions that elected a compiler. Never decremented.
    misses: AtomicU64,
}

#[derive(Default)]
struct Entries {
    images: HashMap<ImageKey, Entry>,
    // The installed program owns this projection. A body image may be shared
    // by many distinct links, so indexing the image itself would keep dead
    // dependency graphs indexed as long as any sibling was live.
    dependencies: HashMap<NativeCodeId, Weak<PreparedNativeCode>>,
    since_sweep: usize,
    sweep_interval: usize,
}

/// Distinct content domains share one weak registry and one flight protocol.
/// A certified group key includes its exact home/version, original ordinal,
/// neutral definitions and declared import contracts. Machine-local owner
/// ids and handles are checked at installation and cannot fragment this key.
#[derive(Clone, Eq, Hash, PartialEq)]
enum ImageKey {
    Program(PreparedProgram),
    LiteralProgram(
        PreparedProgram,
        super::package_literals::GroupPackageLiterals,
    ),
    PackageGroup(PackageGroupCode),
    LiteralPackageGroup(
        PackageGroupCode,
        super::package_literals::GroupPackageLiterals,
    ),
    Group(CertifiedGroupCode, super::HostEntries),
    LiteralGroup(
        CertifiedGroupCode,
        super::package_literals::GroupPackageLiterals,
        super::HostEntries,
    ),
}

impl ImageKey {
    fn prepared(
        prepared: &PreparedProgram,
        literals: &super::package_literals::GroupPackageLiterals,
    ) -> Self {
        if literals.iter().next().is_none() {
            Self::Program(prepared.clone())
        } else {
            Self::LiteralProgram(prepared.clone(), literals.clone())
        }
    }

    fn group(
        group: &CertifiedGroupCode,
        literals: &super::package_literals::GroupPackageLiterals,
        host_entries: super::HostEntries,
    ) -> Self {
        if literals.iter().next().is_none() {
            Self::Group(group.clone(), host_entries)
        } else {
            Self::LiteralGroup(group.clone(), literals.clone(), host_entries)
        }
    }
}

enum Entry {
    Ready(ReadyImage),
    Compiling(Pending),
}

enum Admission<'a> {
    Ready(Arc<CompiledProgram>, u64),
    Wait(Arc<Joined>, u64),
    Compile(CompileLease<'a>, Disposition),
}

struct ReadyImage {
    image: Weak<CompiledProgram>,
    entry: u64,
}

/// The election identity survives a concurrent nonblocking insert. Its
/// producer may still be running after all followers have gone away.
struct Flight {
    entry: u64,
    compile: u64,
}

struct Pending {
    flight: Arc<Flight>,
    joined: Option<Arc<Joined>>,
}

#[derive(Default)]
struct Joined {
    outcome: Mutex<Option<FlightOutcome>>,
    changed: Condvar,
}

static NEXT_REGISTRY: AtomicU64 = AtomicU64::new(1);

impl Default for ImageRegistry {
    fn default() -> Self {
        Self {
            identity: NEXT_REGISTRY.fetch_add(1, Ordering::Relaxed),
            next_entry: AtomicU64::new(1),
            next_observation: AtomicU64::new(1),
            next_compile: AtomicU64::new(1),
            entries: Mutex::default(),
            hits: AtomicU64::default(),
            misses: AtomicU64::default(),
        }
    }
}

/// Linux's monotonic clock also used by the worker. Failed clock reads remain
/// absent; elapsed durations use Instant independently. No image graph is hashed
/// or formatted for these bounded observations.
fn monotonic_ns() -> Option<u64> {
    let mut value = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: clock_gettime writes only the live, correctly aligned timespec.
    (unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut value) } == 0)
        .then(|| (value.tv_sec as u64) * 1_000_000_000 + value.tv_nsec as u64)
}

#[derive(Clone, Copy)]
enum Disposition {
    LiveHit,
    Absent,
    Expired,
    InFlight,
    ElectedNew,
    ElectedExpired,
    Inserted,
}

impl Disposition {
    fn label(self) -> &'static str {
        match self {
            Self::LiveHit => "live_hit",
            Self::Absent => "absent",
            Self::Expired => "expired",
            Self::InFlight => "in_flight",
            Self::ElectedNew => "elected_absent",
            Self::ElectedExpired => "elected_after_expiry",
            Self::Inserted => "inserted",
        }
    }
}

struct Observation<'a> {
    registry: &'a ImageRegistry,
    sequence: u64,
    operation: &'static str,
    domain: &'static str,
    group: Option<&'a CertifiedGroupCode>,
    started: Instant,
    start_ns: Option<u64>,
    entry: Option<u64>,
    image: Option<u64>,
    disposition: Disposition,
    outcome: &'static str,
    waits: u64,
    wait_ns: u64,
    failed_flights: u64,
    abandoned_flights: u64,
}

impl<'a> Observation<'a> {
    fn new(registry: &'a ImageRegistry, operation: &'static str, key: &'a ImageKey) -> Self {
        let domain = match key {
            ImageKey::Program(_) => "program",
            ImageKey::LiteralProgram(..) => "literal_program",
            ImageKey::Group(..) => "group",
            ImageKey::LiteralGroup(..) => "literal_group",
            ImageKey::PackageGroup(..) => "package_group",
            ImageKey::LiteralPackageGroup(..) => "literal_package_group",
        };
        Self {
            registry,
            sequence: registry.next_observation.fetch_add(1, Ordering::Relaxed),
            operation,
            domain,
            group: match key {
                ImageKey::Group(group, _) | ImageKey::LiteralGroup(group, _, _) => Some(group),
                ImageKey::Program(_)
                | ImageKey::LiteralProgram(..)
                | ImageKey::PackageGroup(..)
                | ImageKey::LiteralPackageGroup(..) => None,
            },
            started: Instant::now(),
            start_ns: monotonic_ns(),
            entry: None,
            image: None,
            disposition: Disposition::Absent,
            outcome: "abandoned",
            waits: 0,
            wait_ns: 0,
            failed_flights: 0,
            abandoned_flights: 0,
        }
    }
}

impl Drop for Observation<'_> {
    fn drop(&mut self) {
        tracing::info!(target: "tidepool_codegen::image_registry",
            schema = 1, process_id = std::process::id(), clock_domain = "CLOCK_MONOTONIC",
            observation_sequence = self.sequence, image_registry = self.registry.identity,
            operation = self.operation, key_domain = self.domain, image_entry = self.entry,
            image_instance = self.image, disposition = self.disposition.label(),
            outcome = self.outcome, start_ns = self.start_ns, end_ns = monotonic_ns(),
            wall_ns = self.started.elapsed().as_nanos() as u64,
            shared_wait_count = self.waits, shared_wait_ns = self.wait_ns,
            failed_flights_observed = self.failed_flights, abandoned_flights_observed = self.abandoned_flights,
            "native image registry decision");
        if let Some(group) = self.group {
            // Borrow exact source facts from this lookup key. No prepared graph
            // is cloned or serialized to observe the association.
            let owner = group.owner();
            tracing::debug!(target: "tidepool_codegen::image_registry",
                schema = 1, process_id = std::process::id(),
                observation_sequence = self.sequence, image_registry = self.registry.identity,
                image_entry = self.entry, image_instance = self.image,
                key_domain = self.domain, disposition = self.disposition.label(), outcome = self.outcome,
                group_unit = owner.unit, group_module = owner.module,
                group_module_version = %DiagnosticDigest(&owner.module_version.0),
                group_iface_sha256 = %DiagnosticDigest(&owner.skinny_iface_sha256),
                group_product_sha256 = %DiagnosticDigest(&owner.product_sha256),
                original_ordinal = group.original_ordinal(),
                "native group image association");
        }
    }
}

struct DiagnosticDigest<'a>(&'a [u8; 32]);

impl std::fmt::Display for DiagnosticDigest<'_> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        for byte in self.0 {
            write!(formatter, "{byte:02x}")?;
        }
        Ok(())
    }
}

#[derive(Clone)]
enum FlightOutcome {
    Ready(Arc<CompiledProgram>),
    Failed,
    Abandoned,
}

impl Pending {
    fn join(&mut self) -> Arc<Joined> {
        Arc::clone(self.joined.get_or_insert_with(Default::default))
    }

    /// Only the caller that removes the pending entry can settle its
    /// followers, even if a displaced compiler finishes later.
    fn finish(self, outcome: impl FnOnce() -> FlightOutcome) {
        if let Some(joined) = self.joined {
            *joined
                .outcome
                .lock()
                .unwrap_or_else(PoisonError::into_inner) = Some(outcome());
            joined.changed.notify_all();
        }
    }
}

impl Joined {
    fn wait(&self) -> FlightOutcome {
        let mut state = self.outcome.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            if let Some(outcome) = state.as_ref() {
                return outcome.clone();
            }
            state = self
                .changed
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }
}

/// The elected compiler's publication obligation. Dropping it on a returned
/// error or panic clears the candidate and wakes followers to retry.
struct CompileLease<'a> {
    registry: &'a ImageRegistry,
    key: &'a ImageKey,
    flight: Arc<Flight>,
    status: LeaseStatus,
    started: Instant,
    start_ns: Option<u64>,
}

enum LeaseStatus {
    Compiling,
    Failed,
    Settled,
}

impl CompileLease<'_> {
    fn publish(mut self, image: Arc<CompiledProgram>) -> Arc<CompiledProgram> {
        let mut entries = self
            .registry
            .entries
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let (existing, publish) = match entries.images.get(self.key) {
            Some(Entry::Ready(ready)) => {
                let existing = ready.image.upgrade();
                let vacancy = existing.is_none().then_some(ready.entry);
                (existing, vacancy)
            }
            Some(Entry::Compiling(current)) => (
                None,
                Arc::ptr_eq(&current.flight, &self.flight).then_some(self.flight.entry),
            ),
            None => (None, Some(self.flight.entry)),
        };
        let pending = publish.and_then(|entry| entries.publish(self.key, &image, entry));
        entries.tick();
        drop(entries);
        if let Some(pending) = pending {
            pending.finish(|| FlightOutcome::Ready(Arc::clone(&image)));
        }
        self.status = LeaseStatus::Settled;
        // CompiledProgram::drop emits diagnostics. Release a losing image
        // only after unlocking the registry and waking any followers.
        let selected = existing.unwrap_or(image);
        self.record(
            if publish.is_some() {
                "published"
            } else {
                "superseded"
            },
            Some(selected.image_instance_id()),
        );
        selected
    }

    fn record(&self, outcome: &'static str, image: Option<u64>) {
        tracing::info!(target: "tidepool_codegen::image_registry",
            schema = 1, process_id = std::process::id(), clock_domain = "CLOCK_MONOTONIC",
            image_registry = self.registry.identity, image_entry = self.flight.entry,
            image_compile = self.flight.compile, image_instance = image, outcome,
            start_ns = self.start_ns, end_ns = monotonic_ns(),
            wall_ns = self.started.elapsed().as_nanos() as u64,
            "native image producer settled");
    }
}

impl Drop for CompileLease<'_> {
    fn drop(&mut self) {
        let (outcome, label) = match self.status {
            LeaseStatus::Settled => return,
            LeaseStatus::Compiling => (FlightOutcome::Abandoned, "abandoned"),
            LeaseStatus::Failed => (FlightOutcome::Failed, "failed"),
        };
        let mut entries = self
            .registry
            .entries
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let retired = match entries.images.get(self.key) {
            Some(Entry::Compiling(current)) if Arc::ptr_eq(&current.flight, &self.flight) => {
                entries.images.remove(self.key)
            }
            _ => None,
        };
        entries.tick();
        drop(entries);
        if let Some(Entry::Compiling(pending)) = retired {
            pending.finish(|| outcome);
        }
        self.record(label, None);
    }
}

impl Entries {
    fn publish(
        &mut self,
        key: &ImageKey,
        image: &Arc<CompiledProgram>,
        entry: u64,
    ) -> Option<Pending> {
        let ready = Entry::Ready(ReadyImage {
            image: Arc::downgrade(image),
            entry,
        });
        match self.images.insert(key.clone(), ready) {
            Some(Entry::Compiling(pending)) => Some(pending),
            _ => None,
        }
    }

    /// Freeze the next interval at the survivor count after each sweep so new
    /// keys cannot postpone collection. At most one key is added per tick,
    /// keeping full scans amortized constant work per indexed operation.
    /// Exact-key dead entries are removed immediately between sweeps.
    fn tick(&mut self) {
        self.since_sweep += 1;
        if self.since_sweep >= self.sweep_interval {
            self.images.retain(|_, entry| match entry {
                Entry::Ready(image) => image.image.strong_count() != 0,
                Entry::Compiling(_) => true,
            });
            self.dependencies.retain(|_, code| code.strong_count() != 0);
            self.since_sweep = 0;
            self.sweep_interval = (self.images.len() + self.dependencies.len()).max(1);
        }
    }
}

impl ImageRegistry {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Reuse the complete immutable link (including ordered dependency edges)
    /// while an installation or another plan still holds it. An address import
    /// needs separate byte-storage evidence; its caller must supply that to
    /// `PreparedNativeCode::prepare` on every use.
    pub fn prepare_without_literal_imports(
        &self,
        code: &NativeCodeRef,
    ) -> Result<Option<Arc<PreparedNativeCode>>, super::CompileError> {
        let definitions = code.body().definitions();
        let globals = definitions.globals();
        if globals
            .iter()
            .any(|global| global.rep == tidepool_repr::execution_schema::RuntimeRep::Address)
        {
            return Ok(None);
        }
        let hit = {
            let mut entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
            let live = entries.dependencies.get(&code.id()).and_then(Weak::upgrade);
            entries.tick();
            live
        };
        if let Some(live) = hit {
            self.hits.fetch_add(1, Ordering::Relaxed);
            tracing::debug!(target: "tidepool_codegen::image_registry",
                image_registry = self.identity, image_instance = live.image().image_instance_id(),
                "native linked dependency reuse");
            return Ok(Some(live));
        }

        // Use the same structural image election as literal-bearing links.
        // Never wait for a flight while holding the registry lock.
        let prepared = Arc::new(PreparedNativeCode::prepare(
            code.clone(),
            &vec![None; globals.len()],
            &Default::default(),
            &Default::default(),
            self,
        )?);
        let mut entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        let slot = entries.dependencies.entry(code.id()).or_default();
        let selected = slot.upgrade().unwrap_or_else(|| {
            *slot = Arc::downgrade(&prepared);
            prepared
        });
        entries.tick();
        Ok(Some(selected))
    }

    /// An existing live image compiled for exactly `key`'s content and target.
    #[must_use]
    pub fn lookup(&self, key: &LinkedProgram) -> Option<Arc<CompiledProgram>> {
        self.lookup_key(ImageKey::Program(key.prepared().clone()))
    }

    pub(super) fn lookup_literal_prepared(
        &self,
        prepared: &PreparedProgram,
        literals: &super::package_literals::GroupPackageLiterals,
    ) -> Option<Arc<CompiledProgram>> {
        self.lookup_key(ImageKey::prepared(prepared, literals))
    }

    pub(super) fn lookup_literal_group(
        &self,
        group: &CertifiedGroupCode,
        literals: &super::package_literals::GroupPackageLiterals,
        host_entries: super::HostEntries,
    ) -> Option<Arc<CompiledProgram>> {
        self.lookup_key(ImageKey::group(group, literals, host_entries))
    }

    /// Never elect a compiler or join a flight. The registry lock protects only
    /// the weak image lookup; a missing, expired or in-flight key is unavailable.
    fn lookup_key(&self, key: ImageKey) -> Option<Arc<CompiledProgram>> {
        let mut observation = Observation::new(self, "lookup", &key);
        let mut entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        let found = match entries.images.get(&key) {
            Some(Entry::Ready(image)) => {
                observation.entry = Some(image.entry);
                let found = image.image.upgrade();
                observation.disposition = if found.is_some() {
                    Disposition::LiveHit
                } else {
                    entries.images.remove(&key);
                    Disposition::Expired
                };
                found
            }
            Some(Entry::Compiling(pending)) => {
                observation.entry = Some(pending.flight.entry);
                observation.disposition = Disposition::InFlight;
                None
            }
            None => None,
        };
        entries.tick();
        if let Some(image) = &found {
            self.hits.fetch_add(1, Ordering::Relaxed);
            observation.image = Some(image.image_instance_id());
            observation.outcome = "ready";
        } else {
            self.misses.fetch_add(1, Ordering::Relaxed);
            observation.outcome = "unavailable";
        }
        drop(entries);
        found
    }

    /// Register `image` as the compiled form of `key`. A live first writer
    /// wins, including against an in-flight compiler. This nonblocking entry
    /// point is for callers that cannot wait while holding machine checkout.
    #[must_use]
    pub fn insert(&self, key: LinkedProgram, image: Arc<CompiledProgram>) -> Arc<CompiledProgram> {
        let key = ImageKey::Program(key.prepared().clone());
        let mut observation = Observation::new(self, "insert", &key);
        let mut entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        let entry = match entries.images.get(&key) {
            Some(Entry::Ready(ready)) => {
                let entry = ready.entry;
                if let Some(existing) = ready.image.upgrade() {
                    entries.tick();
                    drop(entries);
                    observation.entry = Some(entry);
                    observation.image = Some(existing.image_instance_id());
                    observation.disposition = Disposition::LiveHit;
                    observation.outcome = "ready";
                    return existing;
                }
                entry
            }
            Some(Entry::Compiling(pending)) => pending.flight.entry,
            None => self.next_entry.fetch_add(1, Ordering::Relaxed),
        };
        let pending = entries.publish(&key, &image, entry);
        entries.tick();
        drop(entries);
        if let Some(pending) = pending {
            pending.finish(|| FlightOutcome::Ready(Arc::clone(&image)));
        }
        observation.entry = Some(entry);
        observation.image = Some(image.image_instance_id());
        observation.disposition = Disposition::Inserted;
        observation.outcome = "ready";
        image
    }

    /// Share one in-flight compile for this exact linked program. Call only
    /// after releasing a machine checkout: followers may wait while another
    /// thread compiles. The closure runs outside the registry lock; an error
    /// or panic drops the lease and wakes followers to elect another compiler.
    pub fn get_or_compile<E>(
        &self,
        key: &LinkedProgram,
        compile: impl FnOnce() -> Result<Arc<CompiledProgram>, E>,
    ) -> Result<Arc<CompiledProgram>, E> {
        self.get_or_compile_key(ImageKey::Program(key.prepared().clone()), compile)
    }

    /// Share target code compiled from validated definitions before live
    /// imports are selected. Installation still checks every owner and handle.
    pub fn get_or_compile_prepared<E>(
        &self,
        prepared: &PreparedProgram,
        compile: impl FnOnce() -> Result<Arc<CompiledProgram>, E>,
    ) -> Result<Arc<CompiledProgram>, E> {
        self.get_or_compile_key(ImageKey::Program(prepared.clone()), compile)
    }

    pub(super) fn get_or_compile_literal_prepared<E>(
        &self,
        prepared: &PreparedProgram,
        literals: &super::package_literals::GroupPackageLiterals,
        compile: impl FnOnce() -> Result<Arc<CompiledProgram>, E>,
    ) -> Result<Arc<CompiledProgram>, E> {
        self.get_or_compile_key(ImageKey::prepared(prepared, literals), compile)
    }

    /// Share an exact worker-certified source group across concurrent native
    /// demand. Failed or panicked compiles release their flight for retry.
    pub fn get_or_compile_group<E>(
        &self,
        group: &CertifiedGroup,
        compile: impl FnOnce() -> Result<Arc<CompiledProgram>, E>,
    ) -> Result<Arc<CompiledProgram>, E> {
        self.get_or_compile_group_code(&group.code_identity(), compile)
    }

    pub fn get_or_compile_group_code<E>(
        &self,
        group: &CertifiedGroupCode,
        compile: impl FnOnce() -> Result<Arc<CompiledProgram>, E>,
    ) -> Result<Arc<CompiledProgram>, E> {
        self.get_or_compile_key(
            ImageKey::Group(group.clone(), super::HostEntries::All),
            compile,
        )
    }

    pub(super) fn get_or_compile_literal_group<E>(
        &self,
        group: &CertifiedGroupCode,
        literals: &super::package_literals::GroupPackageLiterals,
        host_entries: super::HostEntries,
        compile: impl FnOnce() -> Result<Arc<CompiledProgram>, E>,
    ) -> Result<Arc<CompiledProgram>, E> {
        self.get_or_compile_key(ImageKey::group(group, literals, host_entries), compile)
    }

    pub(super) fn get_or_compile_literal_package_group<E>(
        &self,
        group: &PackageGroupCode,
        literals: &super::package_literals::GroupPackageLiterals,
        compile: impl FnOnce() -> Result<Arc<CompiledProgram>, E>,
    ) -> Result<Arc<CompiledProgram>, E> {
        let key = if literals.iter().next().is_none() {
            ImageKey::PackageGroup(group.clone())
        } else {
            ImageKey::LiteralPackageGroup(group.clone(), literals.clone())
        };
        self.get_or_compile_key(key, compile)
    }

    fn admit<'a>(&'a self, key: &'a ImageKey) -> Admission<'a> {
        let mut entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        let (entry, disposition) = match entries.images.get_mut(key) {
            Some(Entry::Ready(ready)) => {
                let entry = ready.entry;
                if let Some(image) = ready.image.upgrade() {
                    entries.tick();
                    return Admission::Ready(image, entry);
                }
                (entry, Disposition::ElectedExpired)
            }
            Some(Entry::Compiling(pending)) => {
                let wait = Admission::Wait(pending.join(), pending.flight.entry);
                entries.tick();
                return wait;
            }
            None => (
                self.next_entry.fetch_add(1, Ordering::Relaxed),
                Disposition::ElectedNew,
            ),
        };
        let flight = Arc::new(Flight {
            entry,
            compile: self.next_compile.fetch_add(1, Ordering::Relaxed),
        });
        entries.images.insert(
            key.clone(),
            Entry::Compiling(Pending {
                flight: Arc::clone(&flight),
                joined: None,
            }),
        );
        entries.tick();
        drop(entries);
        let lease = CompileLease {
            registry: self,
            key,
            flight,
            status: LeaseStatus::Compiling,
            started: Instant::now(),
            start_ns: monotonic_ns(),
        };
        Admission::Compile(lease, disposition)
    }

    fn get_or_compile_key<E>(
        &self,
        key: ImageKey,
        compile: impl FnOnce() -> Result<Arc<CompiledProgram>, E>,
    ) -> Result<Arc<CompiledProgram>, E> {
        let mut observation = Observation::new(self, "get_or_compile", &key);
        loop {
            let (image, entry) = match self.admit(&key) {
                Admission::Ready(image, entry) => (image, entry),
                Admission::Wait(joined, entry) => {
                    let wait = Instant::now();
                    observation.waits += 1;
                    let outcome = joined.wait();
                    observation.wait_ns += wait.elapsed().as_nanos() as u64;
                    match outcome {
                        FlightOutcome::Ready(image) => (image, entry),
                        FlightOutcome::Failed => {
                            observation.failed_flights += 1;
                            continue;
                        }
                        FlightOutcome::Abandoned => {
                            observation.abandoned_flights += 1;
                            continue;
                        }
                    }
                }
                Admission::Compile(mut lease, disposition) => {
                    self.misses.fetch_add(1, Ordering::Relaxed);
                    observation.entry = Some(lease.flight.entry);
                    observation.disposition = disposition;
                    let span = tracing::info_span!(target: "tidepool_codegen::image_registry", "native_image_producer",
                        image_registry = self.identity, image_entry = lease.flight.entry, image_compile = lease.flight.compile);
                    let _entered = span.enter();
                    match compile() {
                        Ok(image) => {
                            let selected = lease.publish(image);
                            observation.image = Some(selected.image_instance_id());
                            observation.outcome = "ready";
                            return Ok(selected);
                        }
                        Err(error) => {
                            lease.status = LeaseStatus::Failed;
                            observation.outcome = "failed";
                            return Err(error);
                        }
                    }
                }
            };
            self.hits.fetch_add(1, Ordering::Relaxed);
            observation.entry = Some(entry);
            observation.image = Some(image.image_instance_id());
            observation.disposition = Disposition::LiveHit;
            observation.outcome = "ready";
            return Ok(image);
        }
    }

    /// Lifetime lookups that hit an already-compiled image.
    #[must_use]
    pub fn hits(&self) -> u64 {
        self.hits.load(Ordering::Relaxed)
    }

    /// Lifetime unavailable lookups or admissions that elected a compiler.
    #[must_use]
    pub fn misses(&self) -> u64 {
        self.misses.load(Ordering::Relaxed)
    }
}

#[cfg(test)]
mod tests {
    use super::super::{
        native_code_tests::{prepare, prepare_closed},
        PreparedMachine, PreparedMachineOptions, RunOptions,
    };
    use super::*;
    use proptest::strategy::Strategy;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc;
    use std::time::Duration;
    use tidepool_repr::execution_schema::{
        link_program, testing, Atom, ExprFrame, MachineImports, ScalarLiteral,
    };
    use tidepool_repr::native_code::{NativeCodeBody, NativeCodePlanImport};

    fn closed_package(version: u8, registry: &ImageRegistry) -> Arc<PreparedNativeCode> {
        let mut owner = package_owner();
        owner.defining_version_sha256 = [version; 32];
        let code = PackageGroupCode::admit(
            owner,
            testing::projected_group(testing::wire_program(), 0).unwrap(),
        )
        .unwrap();
        prepare_closed(NativeCodeBody::Package(code), registry)
    }

    fn package_owner() -> tidepool_repr::execution_schema::PackageCodeOwner {
        tidepool_repr::execution_schema::PackageCodeOwner {
            unit: "fixture".into(),
            module: "Fixture".into(),
            compiler_sha256: [1; 32],
            profile_sha256: [2; 32],
            interface_sha256: [3; 32],
            defining_version_sha256: [4; 32],
        }
    }

    fn package_code(
        wire: tidepool_repr::execution_schema::WireProgram,
        ordinal: u32,
    ) -> PackageGroupCode {
        PackageGroupCode::admit(
            package_owner(),
            testing::projected_group(wire, ordinal).unwrap(),
        )
        .unwrap()
    }

    fn prepare_package(code: &PackageGroupCode, registry: &ImageRegistry) -> Arc<CompiledProgram> {
        CompiledProgram::prepare_package_group_code(
            code,
            &[],
            &Default::default(),
            &Default::default(),
            registry,
        )
        .unwrap()
    }

    #[test]
    fn native_preparation_index_is_weak_and_registry_local() {
        let registry = ImageRegistry::new();
        let original = closed_package(1, &ImageRegistry::new());
        let acquire = |registry: &ImageRegistry| {
            registry
                .prepare_without_literal_imports(original.code())
                .unwrap()
                .unwrap()
        };
        let first = acquire(&registry);
        assert!(Arc::ptr_eq(&first, &acquire(&registry)));
        assert!(!Arc::ptr_eq(&first, &acquire(&ImageRegistry::new())));
        let weak = Arc::downgrade(&first);
        let image = Arc::clone(first.image());
        drop(first);
        assert!(weak.upgrade().is_none());
        let next = acquire(&registry);
        assert!(Arc::ptr_eq(next.image(), &image));
        drop(next);
        let unrelated = program();
        for _ in 0..4 {
            assert!(registry.lookup(&unrelated).is_none());
        }
        assert!(registry.entries.lock().unwrap().dependencies.is_empty());

        // Recursive code must stay request-owned. Sealing even one side of
        // this pair without a complete child could permanently pin both.
        use tidepool_repr::execution_schema::{
            GlobalDecl, Group, InventoryOperation, RuntimeRep, ValueId,
        };
        use tidepool_repr::native_code::{NativeCodeComponent, NativeCodePlan};
        let node = |name: &str, child: &str, occurrence| {
            let mut wire = testing::wire_program();
            let Group::NonRecursive(top) = &mut wire.bindings[0] else {
                unreachable!()
            };
            top.identity = testing::identity("Fixture", name);
            wire.globals.push(GlobalDecl {
                identity: testing::identity("Fixture", child),
                rep: RuntimeRep::LiftedRef,
                entry_signature: None,
                required_evaluated: false,
                required_generation: None,
            });
            NativeCodePlan {
                body: NativeCodeBody::Package(package_code(wire, 0)),
                imports: vec![NativeCodePlanImport::Local {
                    occurrence,
                    value: ValueId(0),
                }],
            }
        };
        let codes = NativeCodeComponent::link(
            &[node("left", "right", 1), node("right", "left", 0)],
            &[0, 1],
            &InventoryOperation::new(Default::default()),
        )
        .unwrap();
        let programs = codes
            .iter()
            .map(|code| {
                (
                    code.id(),
                    registry
                        .prepare_without_literal_imports(code)
                        .unwrap()
                        .unwrap(),
                )
            })
            .collect::<std::collections::BTreeMap<_, _>>();
        assert_eq!(programs.len(), 2);
        for program in programs.values() {
            program.retain_complete_children(&programs);
            assert!(program.prepared_children().is_none());
        }
        let weak = programs.values().map(Arc::downgrade).collect::<Vec<_>>();
        drop(programs);
        assert!(weak.iter().all(|program| program.upgrade().is_none()));
    }

    #[test]
    fn package_images_reuse_across_subset_ordinals_without_home_authority() {
        use tidepool_repr::execution_schema::{Group, HeapRhs};
        let registry = ImageRegistry::new();
        // A singleton Bytes group would issue source literal authority on the
        // HOME path. PACKAGE compilation must preserve its separate domain.
        let wire = |bytes: &[u8]| {
            let mut wire = testing::wire_program();
            let Group::NonRecursive(top) = &mut wire.bindings[0] else {
                unreachable!()
            };
            top.binding.rhs = HeapRhs::Bytes(bytes.to_vec());
            wire.expressions.nodes.clear();
            wire
        };
        let code = package_code(wire(b"literal"), 11);
        let first = prepare_package(&code, &registry);
        let reordered = prepare_package(&package_code(wire(b"literal"), 93), &registry);
        assert!(Arc::ptr_eq(&first, &reordered));
        assert!(first.entries.is_empty());
        assert!(first.certified_source().is_none());
        assert!(matches!(
            &first.origin,
            super::super::ImageOrigin::Package { .. }
        ));
        assert!(first.source_literals().is_empty());
        assert!(!Arc::ptr_eq(
            &first,
            &prepare_package(&package_code(wire(b"other"), 11), &registry)
        ));
        for field in 0..4 {
            let mut owner = package_owner();
            match field {
                0 => owner.compiler_sha256 = [9; 32],
                1 => owner.profile_sha256 = [9; 32],
                2 => owner.interface_sha256 = [9; 32],
                _ => owner.defining_version_sha256 = [9; 32],
            }
            let different = PackageGroupCode::admit(
                owner,
                testing::projected_group(wire(b"literal"), 11).unwrap(),
            )
            .unwrap();
            assert!(!Arc::ptr_eq(
                &first,
                &prepare_package(&different, &registry)
            ));
        }
        let weak = Arc::downgrade(&first);
        drop(first);
        drop(reordered);
        assert!(
            weak.upgrade().is_none(),
            "registry retains no package image"
        );
        assert!(prepare_package(&code, &registry)
            .certified_source()
            .is_none());
    }

    #[test]
    fn package_image_keys_keep_selected_literal_storage_and_refuse_missing_owners() {
        use super::super::{package_literals::PackageLiteral, LiteralOwner};
        use tidepool_repr::execution_schema::{
            GlobalDecl, GlobalId, Group, HeapBinding, HeapRhs, ResultContract, RuntimeRep,
            TopBinding, ValueId, ValueRef,
        };
        let registry = ImageRegistry::new();
        let literal = testing::identity("Bytes", "literal");
        let mut consumer = testing::wire_program();
        consumer.signatures[0].results = ResultContract::Returns(vec![RuntimeRep::Address]);
        consumer.expressions.nodes[0] =
            ExprFrame::Return(vec![Atom::Ref(ValueRef::Global(GlobalId(0)))]);
        consumer.globals.push(GlobalDecl {
            identity: literal.clone(),
            rep: RuntimeRep::Address,
            entry_signature: None,
            required_evaluated: true,
            required_generation: None,
        });
        let code = package_code(consumer, 5);
        let owner = [Some(LiteralOwner::Package {
            unit: literal.unit.clone(),
            module: literal.module.clone(),
            binder: literal.clone(),
            interface_digest: [7; 32],
        })];
        let tokens = |bytes: &[u8]| -> std::collections::BTreeMap<_, PackageLiteral> {
            let mut wire = testing::wire_program();
            wire.bindings.push(Group::NonRecursive(TopBinding {
                identity: literal.clone(),
                binding: HeapBinding {
                    id: ValueId(1),
                    rhs: HeapRhs::Bytes(bytes.to_vec()),
                },
            }));
            let target =
                CompiledProgram::compile_prepared_definitions(&testing::prepare(wire).unwrap())
                    .unwrap();
            target.package_literals(|unit, module| {
                (unit == "fixture" && module == "Bytes").then_some([7; 32])
            })
        };
        let mut provider = testing::wire_program();
        provider.expressions.nodes.clear();
        provider.bindings[0] = Group::NonRecursive(TopBinding {
            identity: literal.clone(),
            binding: HeapBinding {
                id: ValueId(0),
                rhs: HeapRhs::Bytes(b"first".to_vec()),
            },
        });
        let mut producer = package_owner();
        producer.module = literal.module.clone();
        producer.interface_sha256 = [7; 32];
        let provider = prepare_closed(
            NativeCodeBody::Package(
                PackageGroupCode::admit(producer, testing::projected_group(provider, 0).unwrap())
                    .unwrap(),
            ),
            &registry,
        );
        let consumer = prepare(
            NativeCodeBody::Package(code.clone()),
            vec![NativeCodePlanImport::External {
                code: provider.code().clone(),
                value: ValueId(0),
            }],
            &owner,
            &tokens(b"first"),
            &Default::default(),
            &registry,
        );
        // Incomplete children cannot be published. Once complete, ownership
        // follows the exact code edge and lasts no longer than its parent.
        consumer.retain_complete_children(&Default::default());
        assert!(consumer.prepared_children().is_none());
        let programs = [(provider.code().id(), provider.clone())].into();
        consumer.retain_complete_children(&programs);
        assert!(consumer.prepared_children().is_none());
        provider.retain_complete_children(&programs);
        consumer.retain_complete_children(&programs);
        let [child] = consumer.prepared_children().unwrap() else {
            panic!("expected one complete imported child")
        };
        assert!(Arc::ptr_eq(child, &provider));
        let weak = Arc::downgrade(&provider);
        drop(programs);
        drop(provider);
        assert!(weak.upgrade().is_some());
        // An already compiled consumer still needs its literal storage proof.
        assert!(registry
            .prepare_without_literal_imports(consumer.code())
            .unwrap()
            .is_none());
        let prepare = |tokens: &std::collections::BTreeMap<_, PackageLiteral>| {
            CompiledProgram::prepare_package_group_code(
                &code,
                &owner,
                tokens,
                &Default::default(),
                &registry,
            )
            .unwrap()
        };
        drop(consumer);
        assert!(weak.upgrade().is_none());
        let first_tokens = tokens(b"first");
        let first = prepare(&first_tokens);
        assert_eq!(first.import_is_literal(GlobalId(0)), Some(true));
        assert!(Arc::ptr_eq(&first, &prepare(&first_tokens)));
        assert!(!Arc::ptr_eq(&first, &prepare(&tokens(b"second"))));
        let before = registry.misses();
        assert!(matches!(
            CompiledProgram::prepare_package_group_code(
                &code,
                &[],
                &first_tokens,
                &Default::default(),
                &registry,
            ),
            Err(super::super::CompileError::LiteralImportCount {
                globals: 1,
                owners: 0
            })
        ));
        let wrong_owner = [Some(LiteralOwner::Package {
            unit: literal.unit.clone(),
            module: literal.module.clone(),
            binder: literal.clone(),
            interface_digest: [8; 32],
        })];
        assert!(matches!(CompiledProgram::prepare_package_group_code(
            &code, &wrong_owner, &first_tokens, &Default::default(), &registry,
        ), Err(super::super::CompileError::PackageLiteralContract(binder)) if *binder == literal));
        assert_eq!(
            registry.misses(),
            before,
            "literal refusal precedes cache admission"
        );
        assert!(first.certified_source().is_none());
        assert!(first.source_literals().is_empty());
    }

    #[test]
    fn world_execution_publication_preserves_selected_package_domain_and_custody() {
        use super::super::{
            BatchLeaseRequest, BatchProgram, PreparedMachine, PreparedMachineOptions,
        };
        use crate::binding_table::BindingPromotionError;
        use tidepool_repr::execution_schema::ValueId;
        let registry = ImageRegistry::new();
        let package = closed_package(1, &registry);
        let merged_package = closed_package(2, &registry);
        let later_package = closed_package(3, &registry);
        assert_ne!(package.code().id(), merged_package.code().id());
        assert_ne!(package.code().id(), later_package.code().id());
        assert_ne!(merged_package.code().id(), later_package.code().id());
        let mut machine = PreparedMachine::empty(PreparedMachineOptions {
            nursery_bytes: 4096,
        })
        .unwrap();
        let mut tree = crate::scope::ScopeTree::new();
        let public = tree.mint_isolated();
        let private = tree.mint_isolated();
        let capture = tree.mint_isolated();
        let parked = tree.mint_isolated();
        let later = tree.mint_isolated();
        let merged_private = tree.mint_isolated();
        let mut table = crate::binding_table::BindingTable::new();
        let admitted = table.scope_snapshot(&tree, public).unwrap();
        let domain = table
            .native_domain_selection_in(&tree, public)
            .unwrap()
            .current();
        table
            .seed_world_execution_scope(&tree, public, private, &admitted)
            .unwrap();
        table.seed_detached_scope(&tree, public, capture);
        assert_eq!(
            table
                .native_domain_selection_in(&tree, private)
                .unwrap()
                .current(),
            domain
        );
        assert_ne!(
            table
                .native_domain_selection_in(&tree, capture)
                .unwrap()
                .current(),
            domain,
            "ordinary captures keep their independent domain labels"
        );
        let stale_private = table.scope_snapshot(&tree, private).unwrap();
        let capture_before = table.scope_snapshot(&tree, capture).unwrap();
        let stale_delta = table
            .prepare_world_execution_selection_delta(&tree, private, &stale_private)
            .unwrap();
        assert!(matches!(
            table.seed_world_execution_scope(&tree, public, capture, &admitted,),
            Err(BindingPromotionError::UnverifiableSourceSelection)
        ));
        assert_eq!(
            table.scope_snapshot(&tree, capture).unwrap(),
            capture_before
        );
        let installed = machine
            .install_shared_batch_with_leases(
                vec![BatchProgram {
                    image: Arc::clone(package.image()),
                    imports: vec![],
                }],
                vec![BatchLeaseRequest::new(
                    0,
                    package.request(domain, ValueId(0)).unwrap(),
                )],
            )
            .unwrap();
        let actual = installed.leases[0].clone();
        let owned = table
            .register_source_instances_in_domains(
                &tree,
                private,
                installed.source_attachments,
                &machine,
            )
            .ok()
            .unwrap()
            .selected_keys();
        let completed = table.scope_snapshot(&tree, private).unwrap();
        let before = table.scope_snapshot(&tree, public).unwrap();
        assert!(matches!(
            table.prepare_world_execution_selection_delta(&tree, private, &stale_private),
            Err(BindingPromotionError::ConflictingSourceOrigin)
        ));
        assert_eq!(table.scope_snapshot(&tree, public).unwrap(), before);
        let stale_publication = table
            .prepare_exact_publication_in(&tree, private, public, &[], &owned)
            .unwrap();
        assert!(matches!(
            table.prepare_world_execution_selection(
                &tree,
                private,
                public,
                &stale_delta,
                stale_publication,
            ),
            Err(BindingPromotionError::ConflictingSourceOrigin)
        ));
        assert_eq!(table.scope_snapshot(&tree, public).unwrap(), before);
        let private_selection = table
            .prepare_world_execution_selection_delta(&tree, private, &completed)
            .unwrap();
        let missing = table
            .prepare_exact_publication_in(&tree, private, public, &[], &[])
            .unwrap();
        assert!(matches!(
            table.prepare_world_execution_selection(
                &tree,
                private,
                public,
                &private_selection,
                missing,
            ),
            Err(BindingPromotionError::MissingOrForeignSourceInstance)
        ));
        assert_eq!(table.scope_snapshot(&tree, public).unwrap(), before);
        let custody = table
            .prepare_exact_publication_in(&tree, private, public, &[], &owned)
            .unwrap();
        table.reserve_promotion(&tree, custody).unwrap().commit();
        assert!(
            table
                .native_domain_selection_in(&tree, public)
                .unwrap()
                .roots()
                .is_empty(),
            "generic custody publication does not select a package instance"
        );
        let prepared = table
            .prepare_exact_publication_in(&tree, private, public, &[], &owned)
            .unwrap();
        assert!(matches!(
            table.prepare_world_execution_selection(
                &tree,
                capture,
                public,
                &private_selection,
                prepared,
            ),
            Err(BindingPromotionError::ConflictingSourceOrigin)
        ));
        assert!(table
            .native_domain_selection_in(&tree, public)
            .unwrap()
            .roots()
            .is_empty());
        let prepared = table
            .prepare_exact_publication_in(&tree, private, public, &[], &owned)
            .unwrap();
        let prepared = table
            .prepare_world_execution_selection(&tree, private, public, &private_selection, prepared)
            .unwrap();
        table.reserve_promotion(&tree, prepared).unwrap().commit();
        let selected = table.native_domain_selection_in(&tree, public).unwrap();
        assert_eq!(selected.current(), domain);
        assert_eq!(
            selected.roots().len(),
            1,
            "one actual selected package root"
        );
        let held = selected.roots().values().next().unwrap();
        assert_eq!(held.instance(), actual.instance());
        assert_eq!(held.handle(), actual.handle());
        assert!(
            table
                .native_domain_selection_in(&tree, capture)
                .unwrap()
                .roots()
                .is_empty(),
            "the preexisting capture retains its immutable empty selection"
        );
        drop(selected);
        let published = table.scope_snapshot(&tree, public).unwrap();
        let stale = table
            .prepare_exact_publication_in(&tree, private, public, &[], &owned)
            .unwrap();
        let repeated = table
            .prepare_world_execution_selection(&tree, private, public, &private_selection, stale)
            .unwrap();
        drop(repeated);
        assert_eq!(table.scope_snapshot(&tree, public).unwrap(), published);

        table
            .seed_world_execution_scope(&tree, public, parked, &published)
            .unwrap();
        table
            .seed_world_execution_scope(&tree, public, later, &published)
            .unwrap();
        table
            .seed_world_execution_scope(&tree, public, merged_private, &published)
            .unwrap();
        let merged_domain = table
            .native_domain_selection_in(&tree, merged_private)
            .unwrap()
            .current();
        let merged_install = machine
            .install_shared_batch_with_leases(
                vec![BatchProgram {
                    image: Arc::clone(merged_package.image()),
                    imports: vec![],
                }],
                vec![BatchLeaseRequest::new(
                    0,
                    merged_package.request(merged_domain, ValueId(0)).unwrap(),
                )],
            )
            .unwrap();
        let merged_actual = merged_install.leases[0].clone();
        let merged_owned = table
            .register_source_instances_in_domains(
                &tree,
                merged_private,
                merged_install.source_attachments,
                &machine,
            )
            .ok()
            .unwrap()
            .selected_keys();
        let merged_completed = table.scope_snapshot(&tree, merged_private).unwrap();
        let merged_delta = table
            .prepare_world_execution_selection_delta(&tree, merged_private, &merged_completed)
            .unwrap();
        let later_domain = table
            .native_domain_selection_in(&tree, later)
            .unwrap()
            .current();
        let later_install = machine
            .install_shared_batch_with_leases(
                vec![BatchProgram {
                    image: Arc::clone(later_package.image()),
                    imports: vec![],
                }],
                vec![BatchLeaseRequest::new(
                    0,
                    later_package.request(later_domain, ValueId(0)).unwrap(),
                )],
            )
            .unwrap();
        let later_actual = later_install.leases[0].clone();
        let later_owned = table
            .register_source_instances_in_domains(
                &tree,
                later,
                later_install.source_attachments,
                &machine,
            )
            .ok()
            .unwrap()
            .selected_keys();
        let later_completed = table.scope_snapshot(&tree, later).unwrap();
        let later_delta = table
            .prepare_world_execution_selection_delta(&tree, later, &later_completed)
            .unwrap();
        let later_prepared = table
            .prepare_exact_publication_in(&tree, later, public, &[], &later_owned)
            .unwrap();
        let later_prepared = table
            .prepare_world_execution_selection(&tree, later, public, &later_delta, later_prepared)
            .unwrap();
        table
            .reserve_promotion(&tree, later_prepared)
            .unwrap()
            .commit();
        let merged_prepared = table
            .prepare_exact_publication_in(&tree, merged_private, public, &[], &merged_owned)
            .unwrap();
        let merged_prepared = table
            .prepare_world_execution_selection(
                &tree,
                merged_private,
                public,
                &merged_delta,
                merged_prepared,
            )
            .unwrap();
        table
            .reserve_promotion(&tree, merged_prepared)
            .unwrap()
            .commit();
        let latest = table.scope_snapshot(&tree, public).unwrap();
        let latest_roots = table
            .native_domain_selection_in(&tree, public)
            .unwrap()
            .roots()
            .clone();
        assert_eq!(latest_roots.len(), 3);
        assert!(latest_roots
            .values()
            .any(|lease| lease.handle() == later_actual.handle()));
        assert!(latest_roots
            .values()
            .any(|lease| lease.handle() == merged_actual.handle()));

        let parked_completed = table.scope_snapshot(&tree, parked).unwrap();
        let parked_delta = table
            .prepare_world_execution_selection_delta(&tree, parked, &parked_completed)
            .unwrap();
        let unchanged = table
            .prepare_exact_publication_in(&tree, parked, public, &[], &[])
            .unwrap();
        let unchanged = table
            .prepare_world_execution_selection(&tree, parked, public, &parked_delta, unchanged)
            .unwrap();
        table.reserve_promotion(&tree, unchanged).unwrap().commit();
        assert_eq!(table.scope_snapshot(&tree, public).unwrap(), latest);
        let after_roots = table
            .native_domain_selection_in(&tree, public)
            .unwrap()
            .roots()
            .clone();
        assert_eq!(after_roots.len(), latest_roots.len());
        for (key, before) in &latest_roots {
            let after = after_roots
                .get(key)
                .expect("later public source remains selected");
            assert_eq!(after.instance(), before.instance());
            assert_eq!(after.handle(), before.handle());
        }

        for scope in [parked, later, merged_private] {
            for lease in table.drain_scope_with_sources(scope).source_instances {
                assert!(machine.release(lease.handle()));
            }
        }
        assert!(table
            .drain_scope_with_sources(private)
            .source_instances
            .is_empty());
        for lease in table.drain_scope_with_sources(public).source_instances {
            assert!(machine.release(lease.handle()));
        }
        machine.collect_major(machine.quiesce().unwrap()).unwrap();
        assert_eq!(machine.residency().programs, 0);
    }

    #[test]
    fn world_execution_preserves_latest_public_source_after_unchanged_private_work() {
        use super::super::{
            BatchLeaseRequest, BatchProgram, PreparedMachine, PreparedMachineOptions,
        };
        use crate::binding_table::BindingPromotionError;
        use crate::suspension::RealmId;
        use tidepool_repr::execution_schema::{CachedHomeOwner, ModuleVersion, ValueId};

        fn owner(version: u8) -> CachedHomeOwner {
            CachedHomeOwner {
                unit: "unit".into(),
                module: "Source".into(),
                module_version: ModuleVersion([version; 32]),
                skinny_iface_sha256: [version; 32],
                product_sha256: [version; 32],
            }
        }

        fn install(
            machine: &mut PreparedMachine<'_>,
            table: &mut crate::binding_table::BindingTable,
            tree: &crate::scope::ScopeTree,
            scope: crate::scope::ScopeId,
            package: &Arc<PreparedNativeCode>,
        ) -> super::super::NativeInstanceLease {
            let domain = table
                .native_domain_selection_in(tree, scope)
                .unwrap()
                .current();
            let receipt = machine
                .install_shared_batch_with_leases(
                    vec![BatchProgram {
                        image: Arc::clone(package.image()),
                        imports: vec![],
                    }],
                    vec![BatchLeaseRequest::new(
                        0,
                        package.request(domain, ValueId(0)).unwrap(),
                    )],
                )
                .unwrap();
            table
                .register_source_instances_in_domains(
                    tree,
                    scope,
                    receipt.source_attachments,
                    machine,
                )
                .ok()
                .unwrap();
            receipt.leases[0].clone()
        }

        fn publish_selected(
            table: &mut crate::binding_table::BindingTable,
            tree: &crate::scope::ScopeTree,
            source: crate::scope::ScopeId,
            target: crate::scope::ScopeId,
            owner: CachedHomeOwner,
        ) {
            let mut origin = table
                .prepare_source_owner_origin_in(tree, source, owner.clone())
                .unwrap();
            let changes = table
                .prepare_declaration_binding_changes_with_custody_in(
                    tree,
                    source,
                    &mut origin,
                    &[],
                    &[],
                    &[],
                )
                .unwrap();
            table
                .reserve_declaration(tree, Some(origin), changes)
                .unwrap()
                .commit();
            let prepared = table
                .prepare_authored_source_publication_in(tree, source, target, &[], &[], &[owner])
                .unwrap();
            table.reserve_promotion(tree, prepared).unwrap().commit();
        }

        let registry = ImageRegistry::new();
        let mut machine = PreparedMachine::empty(PreparedMachineOptions {
            nursery_bytes: 4096,
        })
        .unwrap();
        let mut tree = crate::scope::ScopeTree::new();
        let public = tree.mint_isolated();
        let seed = tree.mint_isolated();
        let later = tree.mint_isolated();
        let private = tree.mint_isolated();
        let mut table = crate::binding_table::BindingTable::new();

        let seed_lease = install(
            &mut machine,
            &mut table,
            &tree,
            seed,
            &closed_package(1, &registry),
        );
        publish_selected(&mut table, &tree, seed, public, owner(3));
        let original = table.scope_snapshot(&tree, public).unwrap();
        assert!(table
            .native_domain_selection_in(&tree, public)
            .unwrap()
            .roots()
            .values()
            .any(|lease| lease.handle() == seed_lease.handle()));

        table
            .seed_world_execution_scope(&tree, public, private, &original)
            .unwrap();

        let later_lease = install(
            &mut machine,
            &mut table,
            &tree,
            later,
            &closed_package(3, &registry),
        );
        publish_selected(&mut table, &tree, later, public, owner(5));
        let completed = table.scope_snapshot(&tree, private).unwrap();
        let private_selection = table
            .prepare_world_execution_selection_delta(&tree, private, &completed)
            .unwrap();
        let selected = table.native_domain_selection_in(&tree, public).unwrap();
        assert_eq!(selected.roots().len(), 2);
        assert!(selected
            .roots()
            .values()
            .any(|lease| lease.handle() == later_lease.handle()));
        drop(selected);

        let prepared = table
            .prepare_exact_publication_in(&tree, private, public, &[], &[])
            .unwrap();
        let prepared = table
            .prepare_world_execution_selection(&tree, private, public, &private_selection, prepared)
            .unwrap();
        table.reserve_promotion(&tree, prepared).unwrap().commit();
        assert!(table.drain_scope_with_sources(private).bindings.is_empty());
        let selected = table.native_domain_selection_in(&tree, public).unwrap();
        assert_eq!(selected.roots().len(), 2);
        let held = selected
            .roots()
            .values()
            .find(|lease| lease.handle() == later_lease.handle())
            .unwrap();
        let readable = machine
            .retain_handle_value(held.handle(), RealmId::ROOT)
            .unwrap();
        assert!(machine.release(readable));
        drop(selected);

        for scope in [seed, later] {
            for lease in table.drain_scope_with_sources(scope).source_instances {
                assert!(machine.release(lease.handle()));
            }
        }
        for lease in table.drain_scope_with_sources(public).source_instances {
            assert!(machine.release(lease.handle()));
        }

        let disjoint_public = tree.mint_isolated();
        let disjoint_seed = tree.mint_isolated();
        let disjoint_private = tree.mint_isolated();
        let disjoint_later = tree.mint_isolated();
        install(
            &mut machine,
            &mut table,
            &tree,
            disjoint_seed,
            &closed_package(21, &registry),
        );
        publish_selected(&mut table, &tree, disjoint_seed, disjoint_public, owner(23));
        let original = table.scope_snapshot(&tree, disjoint_public).unwrap();
        table
            .seed_world_execution_scope(&tree, disjoint_public, disjoint_private, &original)
            .unwrap();
        table
            .seed_world_execution_scope(&tree, disjoint_public, disjoint_later, &original)
            .unwrap();
        install(
            &mut machine,
            &mut table,
            &tree,
            disjoint_private,
            &closed_package(24, &registry),
        );
        install(
            &mut machine,
            &mut table,
            &tree,
            disjoint_later,
            &closed_package(26, &registry),
        );
        let later_completed = table.scope_snapshot(&tree, disjoint_later).unwrap();
        let later_selection = table
            .prepare_world_execution_selection_delta(&tree, disjoint_later, &later_completed)
            .unwrap();
        let later_keys = table.source_instance_keys_in(&tree, disjoint_later);
        let later_prepared = table
            .prepare_exact_publication_in(&tree, disjoint_later, disjoint_public, &[], &later_keys)
            .unwrap();
        let later_prepared = table
            .prepare_world_execution_selection(
                &tree,
                disjoint_later,
                disjoint_public,
                &later_selection,
                later_prepared,
            )
            .unwrap();
        table
            .reserve_promotion(&tree, later_prepared)
            .unwrap()
            .commit();

        let private_completed = table.scope_snapshot(&tree, disjoint_private).unwrap();
        let private_selection = table
            .prepare_world_execution_selection_delta(&tree, disjoint_private, &private_completed)
            .unwrap();
        let private_keys = table.source_instance_keys_in(&tree, disjoint_private);
        let private_prepared = table
            .prepare_exact_publication_in(
                &tree,
                disjoint_private,
                disjoint_public,
                &[],
                &private_keys,
            )
            .unwrap();
        let private_prepared = table
            .prepare_world_execution_selection(
                &tree,
                disjoint_private,
                disjoint_public,
                &private_selection,
                private_prepared,
            )
            .unwrap();
        table
            .reserve_promotion(&tree, private_prepared)
            .unwrap()
            .commit();
        assert_eq!(
            table
                .native_domain_selection_in(&tree, disjoint_public)
                .unwrap()
                .roots()
                .len(),
            3,
            "seed, public B, and disjoint private A all remain selected"
        );
        for scope in [disjoint_seed, disjoint_private, disjoint_later] {
            for lease in table.drain_scope_with_sources(scope).source_instances {
                assert!(machine.release(lease.handle()));
            }
        }
        for lease in table
            .drain_scope_with_sources(disjoint_public)
            .source_instances
        {
            assert!(machine.release(lease.handle()));
        }

        let conflict_public = tree.mint_isolated();
        let conflict_seed = tree.mint_isolated();
        let conflict_private = tree.mint_isolated();
        let conflict_later = tree.mint_isolated();
        let mut table = crate::binding_table::BindingTable::new();
        install(
            &mut machine,
            &mut table,
            &tree,
            conflict_seed,
            &closed_package(6, &registry),
        );
        publish_selected(&mut table, &tree, conflict_seed, conflict_public, owner(8));
        let original = table.scope_snapshot(&tree, conflict_public).unwrap();
        table
            .seed_world_execution_scope(&tree, conflict_public, conflict_private, &original)
            .unwrap();
        table
            .seed_world_execution_scope(&tree, conflict_public, conflict_later, &original)
            .unwrap();

        let private_lease = install(
            &mut machine,
            &mut table,
            &tree,
            conflict_private,
            &closed_package(9, &registry),
        );
        install(
            &mut machine,
            &mut table,
            &tree,
            conflict_later,
            &closed_package(9, &registry),
        );
        let completed = table.scope_snapshot(&tree, conflict_private).unwrap();
        let completed_later = table.scope_snapshot(&tree, conflict_later).unwrap();
        let later_selection = table
            .prepare_world_execution_selection_delta(&tree, conflict_later, &completed_later)
            .unwrap();
        let later_keys = table.source_instance_keys_in(&tree, conflict_later);
        let public_prepared = table
            .prepare_exact_publication_in(&tree, conflict_later, conflict_public, &[], &later_keys)
            .unwrap();
        let public_prepared = table
            .prepare_world_execution_selection(
                &tree,
                conflict_later,
                conflict_public,
                &later_selection,
                public_prepared,
            )
            .unwrap();
        table
            .reserve_promotion(&tree, public_prepared)
            .unwrap()
            .commit();
        let before = table
            .native_domain_selection_in(&tree, conflict_public)
            .unwrap()
            .roots()
            .len();
        assert!(before >= 2);
        let private_keys = table.source_instance_keys_in(&tree, conflict_private);
        let prepared = table
            .prepare_exact_publication_in(
                &tree,
                conflict_private,
                conflict_public,
                &[],
                &private_keys,
            )
            .unwrap();
        let private_selection = table
            .prepare_world_execution_selection_delta(&tree, conflict_private, &completed)
            .unwrap();
        assert!(matches!(
            table.prepare_world_execution_selection(
                &tree,
                conflict_private,
                conflict_public,
                &private_selection,
                prepared,
            ),
            Err(BindingPromotionError::ConflictingSourceOrigin)
        ));
        assert_eq!(
            table
                .native_domain_selection_in(&tree, conflict_public)
                .unwrap()
                .roots()
                .len(),
            before
        );
        let selected = table
            .native_domain_selection_in(&tree, conflict_public)
            .unwrap();
        assert!(!selected
            .roots()
            .values()
            .any(|lease| lease.handle() == private_lease.handle()));
        drop(selected);

        for scope in [conflict_seed, conflict_private, conflict_later] {
            for lease in table.drain_scope_with_sources(scope).source_instances {
                assert!(machine.release(lease.handle()));
            }
        }
        for lease in table
            .drain_scope_with_sources(conflict_public)
            .source_instances
        {
            assert!(machine.release(lease.handle()));
        }
        machine.collect_major(machine.quiesce().unwrap()).unwrap();
        assert_eq!(machine.residency().programs, 0);
    }

    #[test]
    fn package_definitions_install_independent_instances_and_execute_through_batch_imports() {
        use super::super::{BatchImport, BatchProgram, PreparedCallOptions, PreparedResult};
        use crate::suspension::RealmId;
        use tidepool_repr::execution_schema::{
            GlobalDecl, GlobalId, Group, HeapBinding, HeapRhs, ResultContract, RuntimeRep,
            SignatureId, TopBinding, UpdatePolicy, ValueId, ValueRef,
        };
        let registry = ImageRegistry::new();
        let mut package = testing::wire_program();
        package.signatures.push(package.signatures[0].clone());
        package.signatures[0].results = ResultContract::Returns(vec![RuntimeRep::LiftedRef]);
        package
            .expressions
            .nodes
            .push(package.expressions.nodes[0].clone());
        package.expressions.nodes[0] =
            ExprFrame::Return(vec![Atom::Ref(ValueRef::Local(ValueId(1)))]);
        let Group::NonRecursive(top) = &mut package.bindings[0] else {
            unreachable!()
        };
        top.binding.rhs = HeapRhs::Thunk {
            signature: SignatureId(0),
            update: UpdatePolicy::Memoize,
            captures: vec![],
            body: 0,
        };
        package.bindings.push(Group::NonRecursive(TopBinding {
            identity: testing::identity("Fixture", "result"),
            binding: HeapBinding {
                id: ValueId(1),
                rhs: HeapRhs::Function {
                    signature: SignatureId(1),
                    parameters: vec![],
                    captures: vec![],
                    body: 1,
                },
            },
        }));
        let code = package_code(package.clone(), 3);
        let mut foreign_owner = package_owner();
        foreign_owner.defining_version_sha256 = [9; 32];
        let foreign_code =
            PackageGroupCode::admit(foreign_owner, testing::projected_group(package, 3).unwrap())
                .unwrap();
        let foreign_package = prepare_closed(NativeCodeBody::Package(foreign_code), &registry);
        let package = prepare_closed(NativeCodeBody::Package(code), &registry);
        assert_ne!(package.code().id(), foreign_package.code().id());
        let image = Arc::clone(package.image());
        let mut tree = crate::scope::ScopeTree::new();
        let scopes = [tree.mint_isolated(), tree.mint_isolated()];
        let mut table = crate::binding_table::BindingTable::new();
        let mut consumer = testing::wire_program();
        consumer.signatures[0].results = ResultContract::Returns(vec![RuntimeRep::LiftedRef]);
        consumer.signatures.push(consumer.signatures[0].clone());
        consumer.globals.push(GlobalDecl {
            identity: testing::identity("Fixture", "entry"),
            rep: RuntimeRep::LiftedRef,
            entry_signature: Some(SignatureId(1)),
            required_evaluated: false,
            required_generation: None,
        });
        consumer.expressions.nodes[0] = ExprFrame::Enter {
            callee: Atom::Ref(ValueRef::Global(GlobalId(0))),
            signature: SignatureId(1),
        };
        let target = Arc::new(
            CompiledProgram::compile_prepared_definitions(&testing::prepare(consumer).unwrap())
                .unwrap(),
        );
        let mut machine = PreparedMachine::empty(PreparedMachineOptions {
            nursery_bytes: 4096,
        })
        .unwrap();
        let install = |machine: &mut PreparedMachine<'_>, domain| {
            let batch = vec![
                BatchProgram {
                    image: target.clone(),
                    imports: vec![BatchImport::Source {
                        group: 1,
                        binding: ValueId(0),
                    }],
                },
                BatchProgram {
                    image: image.clone(),
                    imports: vec![],
                },
            ];
            BatchProgram::validate_closed(&batch).unwrap();
            machine
                .install_shared_batch_with_leases(
                    batch,
                    vec![super::super::BatchLeaseRequest::new(
                        1,
                        package.request(domain, ValueId(0)).unwrap(),
                    )],
                )
                .unwrap()
        };
        let domains = scopes.map(|scope| {
            table
                .native_domain_selection_in(&tree, scope)
                .unwrap()
                .current()
        });
        let first_receipt = install(&mut machine, domains[0]);
        let second_receipt = install(&mut machine, domains[1]);
        let left = first_receipt.leases[0].handle();
        let right = second_receipt.leases[0].handle();
        let anchor = first_receipt.leases[0].clone();
        let first_admission = table
            .register_source_instances_in_domains(
                &tree,
                scopes[0],
                first_receipt.source_attachments,
                &machine,
            )
            .ok()
            .unwrap();
        let second_admission = table
            .register_source_instances_in_domains(
                &tree,
                scopes[1],
                second_receipt.source_attachments,
                &machine,
            )
            .ok()
            .unwrap();
        let first = first_receipt.programs;
        let second = second_receipt.programs;
        assert_eq!(
            table
                .native_domain_selection_in(&tree, scopes[0])
                .unwrap()
                .roots()
                .len(),
            1
        );
        assert!(
            table
                .source_domain_selection_in(&tree, scopes[0])
                .unwrap()
                .inherited()
                .is_empty(),
            "package custody grants no HOME selection"
        );
        let foreign_request = foreign_package.request(domains[0], ValueId(1)).unwrap();
        let foreign_permit = table
            .native_slot_permit_in(&tree, scopes[0], &foreign_request)
            .unwrap();
        assert!(machine
            .lookup_world_native_slot(&foreign_permit, Some(&anchor))
            .is_err());
        let closed_with_live_import = vec![BatchProgram {
            image: Arc::clone(&target),
            imports: vec![BatchImport::Existing {
                handle: left,
                entry_signature: image
                    .export_contract(ValueId(0))
                    .unwrap()
                    .entry_signature
                    .cloned(),
            }],
        }];
        assert!(
            BatchProgram::validate_closed(&closed_with_live_import).is_err(),
            "closed code cannot acquire a live root"
        );
        let request = package.request(domains[0], ValueId(1)).unwrap();
        let permit = table
            .native_slot_permit_in(&tree, scopes[0], &request)
            .unwrap();
        let witness = machine
            .lookup_world_native_slot(&permit, Some(&anchor))
            .unwrap()
            .unwrap();
        let sibling = machine
            .retain_world_native_export(&witness, &permit)
            .unwrap();
        let slots = machine
            .prepare_world_native_slot_publication(vec![(permit.clone(), witness.instance())])
            .unwrap();
        assert_eq!(sibling.lease().instance(), anchor.instance());
        let sibling_handle = sibling.lease().handle();
        let sibling_admission = table
            .register_source_instances_in_domains(&tree, scopes[0], vec![sibling], &machine)
            .ok()
            .unwrap();
        machine.commit_world_native_slots(slots);
        let reused = table
            .retained_world_native_attachment(&permit, &witness)
            .unwrap();
        assert_eq!(reused.lease().handle(), sibling_handle);
        let repeated = table
            .register_source_instances_in_domains(&tree, scopes[0], vec![reused], &machine)
            .ok()
            .unwrap();
        assert!(repeated.is_empty());
        assert!(table
            .rollback_source_admission(scopes[0], &repeated)
            .unwrap()
            .is_empty());
        assert_eq!(
            machine.residency().programs,
            4,
            "sibling reuse must not reinstall the package image"
        );
        assert_ne!(first[1], second[1]);

        assert_ne!(
            machine.handle_current_pointer(left),
            machine.handle_current_pointer(right),
            "shared native code must use distinct instance closures"
        );
        let target_roots =
            [first[0], second[0]].map(|target| machine.retain_top(target, ValueId(0)).unwrap());
        assert!(!machine.handle_is_evaluated(left).unwrap());
        assert!(!machine.handle_is_evaluated(right).unwrap());
        let call = PreparedCallOptions {
            observation_budget: 0,
            collect_before_observation: true,
        };
        for (index, ids) in [first, second].iter().enumerate() {
            let expected = machine.retain_top(ids[1], ValueId(1)).unwrap();
            let result = machine
                .run_entry_retained(ids[0], ValueId(0), &[], call, RealmId::ROOT)
                .unwrap();
            let [PreparedResult::Managed(returned)] = result.values.as_slice() else {
                panic!("package CAF returns its own instance's result function");
            };
            assert_eq!(
                machine.handle_current_pointer(*returned),
                machine.handle_current_pointer(expected)
            );
            assert!(machine.handle_is_evaluated(left).unwrap());
            assert_eq!(
                machine.handle_is_evaluated(right).unwrap(),
                index == 1,
                "forcing the first instance must leave the second CAF unevaluated"
            );
            assert!(machine.release(*returned));
            assert!(machine.release(expected));
        }
        for root in target_roots {
            assert!(machine.release(root));
        }
        let capture = tree.mint_child(scopes[0]).unwrap();
        table.seed_scope(&tree, scopes[0], capture);
        assert_eq!(
            table
                .native_domain_selection_in(&tree, capture)
                .unwrap()
                .roots()
                .len(),
            2
        );
        for (scope, admission) in [
            (scopes[0], &sibling_admission),
            (scopes[0], &first_admission),
            (scopes[1], &second_admission),
        ] {
            for lease in table.rollback_source_admission(scope, admission).unwrap() {
                assert!(machine.release(lease.handle()));
            }
        }
        assert!(
            machine.handle_is_evaluated(left).unwrap(),
            "captured package root survives original admission rollback"
        );
        let released = table.drain_scope_with_sources(capture);
        assert_eq!(released.source_instances.len(), 2);
        assert!(
            released.bindings.is_empty(),
            "package custody never creates compiler namespace bindings"
        );
        for lease in released.source_instances {
            assert!(matches!(
                lease,
                super::super::NativeInstanceLease::Package(_)
            ));
            assert!(machine.release(lease.handle()));
        }
        machine.collect_major(machine.quiesce().unwrap()).unwrap();
        assert_eq!(machine.residency().programs, 0);
    }

    #[test]
    fn native_caf_custody_keeps_original_environment_after_foreign_update() {
        use super::super::{
            BatchImport, BatchLeaseRequest, BatchProgram, PreparedCallOptions, PreparedResult,
        };
        use crate::suspension::RealmId;
        use tidepool_repr::execution_schema::{
            CheckedLayout, ConstructorDecl, ConstructorId, GlobalDecl, GlobalId, Group,
            HeapBinding, HeapRhs, ResultContract, RuntimeRep, SignatureId, TopBinding,
            UpdatePolicy, ValueId, ValueRef,
        };
        let registry = ImageRegistry::new();
        let foreign = testing::identity("Foreign", "unit");
        let mut provider = testing::wire_program();
        provider.constructors.push(ConstructorDecl {
            identity: testing::constructor_identity(foreign.clone(), foreign.clone()),
            host_id: tidepool_repr::DataConId(19_501),
            result_rep: RuntimeRep::LiftedRef,
            tag: 1,
            family_size: 1,
            field_reps: vec![],
            strict_fields: vec![],
            layout: CheckedLayout {
                fields: vec![],
                alignment: 1,
                payload_size: 0,
                root_mask: vec![],
            },
        });
        provider.bindings[0] = Group::NonRecursive(TopBinding {
            identity: foreign.clone(),
            binding: HeapBinding {
                id: ValueId(0),
                rhs: HeapRhs::Constructor {
                    constructor: ConstructorId(0),
                    fields: vec![],
                },
            },
        });
        provider.expressions.nodes.clear();
        let mut provider_owner = package_owner();
        provider_owner.module = "Foreign".into();
        let provider = prepare_closed(
            NativeCodeBody::Package(
                PackageGroupCode::admit(
                    provider_owner,
                    testing::projected_group(provider, 0).unwrap(),
                )
                .unwrap(),
            ),
            &registry,
        );
        let mut wire = testing::wire_program();
        wire.signatures[0].results = ResultContract::Returns(vec![RuntimeRep::LiftedRef]);
        wire.globals.push(GlobalDecl {
            identity: foreign,
            rep: RuntimeRep::LiftedRef,
            entry_signature: None,
            required_evaluated: true,
            required_generation: None,
        });
        wire.expressions.nodes[0] =
            ExprFrame::Return(vec![Atom::Ref(ValueRef::Global(GlobalId(0)))]);
        wire.expressions
            .nodes
            .push(wire.expressions.nodes[0].clone());
        for (index, name) in ["entry", "sibling"].into_iter().enumerate() {
            let top = Group::NonRecursive(TopBinding {
                identity: testing::identity("Fixture", name),
                binding: HeapBinding {
                    id: ValueId(index as u32),
                    rhs: HeapRhs::Thunk {
                        signature: SignatureId(0),
                        update: UpdatePolicy::Memoize,
                        captures: vec![],
                        body: index,
                    },
                },
            });
            if index == 0 {
                wire.bindings[0] = top;
            } else {
                wire.bindings.push(top);
            }
        }
        let package = prepare(
            NativeCodeBody::Package(package_code(wire, 3)),
            vec![NativeCodePlanImport::External {
                code: provider.code().clone(),
                value: ValueId(0),
            }],
            &[None],
            &Default::default(),
            &Default::default(),
            &registry,
        );
        let consumer = |name| {
            let mut wire = testing::wire_program();
            wire.signatures[0].results = ResultContract::Returns(vec![RuntimeRep::LiftedRef]);
            wire.globals.push(GlobalDecl {
                identity: testing::identity("Fixture", name),
                rep: RuntimeRep::LiftedRef,
                entry_signature: Some(SignatureId(0)),
                required_evaluated: false,
                required_generation: None,
            });
            wire.expressions.nodes[0] = ExprFrame::Enter {
                callee: Atom::Ref(ValueRef::Global(GlobalId(0))),
                signature: SignatureId(0),
            };
            Arc::new(
                CompiledProgram::compile_prepared_definitions(&testing::prepare(wire).unwrap())
                    .unwrap(),
            )
        };
        let tree = crate::scope::ScopeTree::new();
        let mut table = crate::binding_table::BindingTable::new();
        let domain = table
            .native_domain_selection_in(&tree, crate::scope::ScopeId::ROOT)
            .unwrap()
            .current();
        let mut machine = PreparedMachine::empty(PreparedMachineOptions {
            nursery_bytes: 4096,
        })
        .unwrap();
        let receipt = machine
            .install_shared_batch_with_leases(
                vec![
                    BatchProgram {
                        image: consumer("entry"),
                        imports: vec![BatchImport::Source {
                            group: 1,
                            binding: ValueId(0),
                        }],
                    },
                    BatchProgram {
                        image: Arc::clone(package.image()),
                        imports: vec![BatchImport::Source {
                            group: 2,
                            binding: ValueId(0),
                        }],
                    },
                    BatchProgram {
                        image: Arc::clone(provider.image()),
                        imports: vec![],
                    },
                ],
                vec![BatchLeaseRequest::new(
                    1,
                    package.request(domain, ValueId(0)).unwrap(),
                )],
            )
            .unwrap();
        let initial_admission = table
            .register_source_instances_in_domains(
                &tree,
                crate::scope::ScopeId::ROOT,
                receipt.source_attachments,
                &machine,
            )
            .ok()
            .unwrap();
        let anchor = &receipt.leases[0];
        let package_program = anchor.instance().program();
        let run = |machine: &mut PreparedMachine<'_>, program| {
            let result = machine
                .run_entry_retained(
                    program,
                    ValueId(0),
                    &[],
                    PreparedCallOptions {
                        observation_budget: 0,
                        collect_before_observation: true,
                    },
                    RealmId::ROOT,
                )
                .unwrap();
            let [PreparedResult::Managed(handle)] = result.values.as_slice() else {
                panic!("actual foreign constructor result")
            };
            *handle
        };
        let returned = run(&mut machine, receipt.programs[0]);
        assert!(machine.handle_is_evaluated(anchor.handle()).unwrap());
        let generic = machine
            .retain_handle_value(anchor.handle(), RealmId::ROOT)
            .unwrap();
        assert!(machine.release(returned));
        let retired = machine.collect_major(machine.quiesce().unwrap()).unwrap();
        assert!(
            !retired.programs.contains(&package_program),
            "selected native instance retains its original environment after CAF update"
        );
        assert_eq!(
            machine.handle_current_pointer(generic),
            machine.handle_current_pointer(anchor.handle())
        );
        let request = package.request(domain, ValueId(1)).unwrap();
        let permit = table
            .native_slot_permit_in(&tree, crate::scope::ScopeId::ROOT, &request)
            .unwrap();
        let witness = machine
            .lookup_world_native_slot(&permit, Some(anchor))
            .unwrap()
            .unwrap();
        let sibling = machine
            .retain_world_native_export(&witness, &permit)
            .unwrap();
        let slots = machine
            .prepare_world_native_slot_publication(vec![(permit, witness.instance())])
            .unwrap();
        let sibling_handle = sibling.lease().handle();
        let sibling_signature = sibling.lease().entry_signature().cloned();
        assert_eq!(sibling.lease().instance(), anchor.instance());
        let sibling_admission = table
            .register_source_instances_in_domains(
                &tree,
                crate::scope::ScopeId::ROOT,
                vec![sibling],
                &machine,
            )
            .ok()
            .unwrap();
        machine.commit_world_native_slots(slots);
        let sibling_consumer = machine
            .install_shared_batch(vec![BatchProgram {
                image: consumer("sibling"),
                imports: vec![BatchImport::Existing {
                    handle: sibling_handle,
                    entry_signature: sibling_signature,
                }],
            }])
            .unwrap()[0];
        let returned = run(&mut machine, sibling_consumer);
        assert!(machine.release(returned));
        for lease in table
            .rollback_source_admission(crate::scope::ScopeId::ROOT, &initial_admission)
            .unwrap()
        {
            assert!(machine.release(lease.handle()));
        }
        assert!(machine.handle_is_evaluated(sibling_handle).unwrap());
        let retired = machine.collect_major(machine.quiesce().unwrap()).unwrap();
        assert!(
            !retired.programs.contains(&package_program),
            "the updated sibling owns defining-instance custody too"
        );
        for lease in table
            .rollback_source_admission(crate::scope::ScopeId::ROOT, &sibling_admission)
            .unwrap()
        {
            assert!(machine.release(lease.handle()));
        }
        let retired = machine.collect_major(machine.quiesce().unwrap()).unwrap();
        assert!(
            retired.programs.contains(&package_program),
            "generic value custody does not retain the original native environment"
        );
        assert!(machine.handle_is_evaluated(generic).unwrap());
        assert_eq!(
            machine.residency().programs,
            1,
            "only the actual foreign constructor's program remains"
        );
        assert!(machine.release(generic));
        machine.collect_major(machine.quiesce().unwrap()).unwrap();
        assert_eq!(machine.residency().programs, 0);
    }

    fn program() -> LinkedProgram {
        program_returning(42)
    }

    fn program_returning(value: i64) -> LinkedProgram {
        let mut wire = testing::wire_program();
        wire.expressions.nodes[0] = ExprFrame::Return(vec![Atom::Scalar(ScalarLiteral::Int {
            bits: 64,
            bytes: value.to_be_bytes().to_vec(),
        })]);
        let prepared = testing::prepare(wire).expect("fixture prepares");
        link_program(prepared, &MachineImports::default()).expect("fixture links")
    }

    fn compiled() -> Arc<CompiledProgram> {
        Arc::new(CompiledProgram::compile(&program()).expect("fixture compiles"))
    }

    #[test]
    fn observations_preserve_live_reuse_expiry_failure_and_abandonment() {
        #[derive(Clone)]
        struct Writer(Arc<Mutex<Vec<u8>>>);
        impl std::io::Write for Writer {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                self.0.lock().unwrap().extend_from_slice(bytes);
                Ok(bytes.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let output = Arc::new(Mutex::new(Vec::new()));
        let writer = Writer(Arc::clone(&output));
        let subscriber = tracing_subscriber::fmt()
            .json()
            .with_ansi(false)
            .with_max_level(tracing::Level::INFO)
            .with_writer(move || writer.clone())
            .finish();
        tracing::subscriber::with_default(subscriber, || {
            let registry = ImageRegistry::new();
            let key = program();
            let first = registry
                .get_or_compile(&key, || Ok::<_, ()>(compiled()))
                .unwrap();
            let reused = registry
                .get_or_compile(&key, || -> Result<_, ()> {
                    panic!("live image must not invoke producer")
                })
                .unwrap();
            assert!(Arc::ptr_eq(&first, &reused));
            drop(first);
            drop(reused);
            assert!(registry
                .get_or_compile(&key, || Err::<Arc<CompiledProgram>, _>(()))
                .is_err());
            let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                registry.get_or_compile(&key, || -> Result<Arc<CompiledProgram>, ()> {
                    panic!("deliberate producer abandonment")
                })
            }));
            assert!(panic.is_err());
            let recovered = registry
                .get_or_compile(&key, || Ok::<_, ()>(compiled()))
                .unwrap();
            assert_eq!(registry.hits(), 1);
            assert_eq!(registry.misses(), 4);
            drop(recovered);
        });
        let bytes = output.lock().unwrap();
        let rows: Vec<serde_json::Value> = std::str::from_utf8(&bytes)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        let decisions: Vec<_> = rows
            .iter()
            .filter(|row| row["fields"]["message"] == "native image registry decision")
            .collect();
        assert_eq!(decisions.len(), 5);
        assert_eq!(decisions[1]["fields"]["disposition"], "live_hit");
        assert_eq!(
            decisions[0]["fields"]["image_instance"],
            decisions[1]["fields"]["image_instance"]
        );
        assert_eq!(
            decisions[2]["fields"]["disposition"],
            "elected_after_expiry"
        );
        assert_eq!(
            decisions[0]["fields"]["image_entry"],
            decisions[2]["fields"]["image_entry"]
        );
        let outcomes: Vec<_> = rows
            .iter()
            .filter(|row| row["fields"]["message"] == "native image producer settled")
            .map(|row| row["fields"]["outcome"].as_str().unwrap())
            .collect();
        assert_eq!(outcomes, ["published", "failed", "abandoned", "published"]);
        for row in decisions {
            assert_eq!(row["fields"]["clock_domain"], "CLOCK_MONOTONIC");
            assert!(
                row["fields"]["end_ns"].as_u64().unwrap()
                    >= row["fields"]["start_ns"].as_u64().unwrap()
            );
        }
    }

    fn wait_for_follower(registry: &ImageRegistry, key: &LinkedProgram) {
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        loop {
            let admitted = {
                let entries = registry.entries.lock().unwrap();
                matches!(entries.images.get(&ImageKey::Program(key.prepared().clone())), Some(Entry::Compiling(pending)) if pending.joined.is_some())
            };
            if admitted {
                return;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "follower did not join flight"
            );
            std::thread::yield_now();
        }
    }

    #[test]
    fn lookup_refuses_absent_expired_and_inflight_without_compiling_or_waiting() {
        let registry = Arc::new(ImageRegistry::new());
        let key = program();
        assert!(registry.lookup(&key).is_none());
        let image = registry.insert(key.clone(), compiled());
        assert!(Arc::ptr_eq(&image, &registry.lookup(&key).unwrap()));
        drop(image);
        assert!(
            registry.lookup(&key).is_none(),
            "weak-only expired image is unavailable"
        );
        let (started, observe) = mpsc::channel();
        let (release, released) = mpsc::channel();
        let producer_registry = registry.clone();
        let producer_key = key.clone();
        let producer = std::thread::spawn(move || {
            producer_registry
                .get_or_compile(&producer_key, || {
                    started.send(()).unwrap();
                    released.recv_timeout(Duration::from_secs(5)).unwrap();
                    Ok::<_, ()>(compiled())
                })
                .unwrap()
        });
        observe.recv_timeout(Duration::from_secs(2)).unwrap();
        let before = CompiledProgram::successful_image_compilations();
        let (looked_up, observed) = mpsc::channel();
        let lookup_registry = registry.clone();
        let lookup = std::thread::spawn(move || {
            looked_up
                .send(lookup_registry.lookup(&key).is_none())
                .unwrap();
        });
        assert!(observed
            .recv_timeout(Duration::from_secs(2))
            .expect("lookup must refuse before producer is released"));
        assert_eq!(CompiledProgram::successful_image_compilations(), before);
        release.send(()).unwrap();
        lookup.join().unwrap();
        let image = producer.join().unwrap();
        assert!(Arc::ptr_eq(&image, &registry.lookup(&program()).unwrap()));
    }

    #[test]
    fn a_miss_then_insert_then_lookup_returns_the_same_arc() {
        let registry = ImageRegistry::new();
        let key = program();
        assert!(
            registry.lookup(&key).is_none(),
            "nothing registered yet: a miss"
        );
        assert_eq!(registry.misses(), 1);
        assert_eq!(registry.hits(), 0);

        let image = compiled();
        let inserted = registry.insert(key.clone(), Arc::clone(&image));
        assert!(Arc::ptr_eq(&inserted, &image));

        let hit = registry.lookup(&key).expect("now registered: a hit");
        assert!(
            Arc::ptr_eq(&hit, &image),
            "a hit returns the exact Arc `insert` registered, not a copy"
        );
        assert_eq!(registry.hits(), 1);
        assert_eq!(registry.misses(), 1);
    }

    #[test]
    fn linked_import_snapshots_share_immutable_code() {
        use tidepool_repr::execution_schema::{
            GlobalDecl, ImportedValue, RuntimeRep, SymbolIdentity,
        };

        let identity = SymbolIdentity {
            unit: "fixture".into(),
            module: "Imports".into(),
            namespace: "value".into(),
            occurrence: "shared".into(),
            record_parent: None,
        };
        let mut wire = testing::wire_program();
        wire.globals.push(GlobalDecl {
            identity: identity.clone(),
            rep: RuntimeRep::LiftedRef,
            entry_signature: None,
            required_evaluated: false,
            required_generation: None,
        });
        let prepared = testing::prepare(wire).unwrap();
        let link = |generation, evaluated| {
            link_program(
                prepared.clone(),
                &MachineImports {
                    values: [(
                        identity.clone(),
                        ImportedValue {
                            identity: identity.clone(),
                            rep: RuntimeRep::LiftedRef,
                            entry_signature: None,
                            generation,
                            evaluated,
                        },
                    )]
                    .into(),
                },
            )
            .unwrap()
        };
        let first = link(1, false);
        let later = link(2, true);
        assert_ne!(first, later, "the installation snapshots remain distinct");
        let registry = ImageRegistry::new();
        let image = registry
            .get_or_compile(&first, || CompiledProgram::compile(&first).map(Arc::new))
            .unwrap();
        let reused = registry
            .get_or_compile(&later, || -> Result<_, super::super::CompileError> {
                panic!("mutable import state must not recompile immutable code")
            })
            .unwrap();
        assert!(Arc::ptr_eq(&image, &reused));
        assert_eq!(registry.misses(), 1);
        assert_eq!(registry.hits(), 1);
    }

    #[test]
    fn a_racing_insert_keeps_the_first_writer() {
        let registry = ImageRegistry::new();
        let key = program();
        let first = compiled();
        let second = compiled();

        let kept_first = registry.insert(key.clone(), Arc::clone(&first));
        assert!(Arc::ptr_eq(&kept_first, &first));

        // A second compile of content-and-target-equal `key` -- as two
        // machines racing the same registry miss would each produce -- must
        // not replace the first: every later caller shares one image.
        let kept_second = registry.insert(key, Arc::clone(&second));
        assert!(
            Arc::ptr_eq(&kept_second, &first),
            "first writer wins the race"
        );
        assert!(!Arc::ptr_eq(&kept_second, &second));
    }

    #[test]
    fn dead_image_and_key_are_reclaimed_while_registry_lives() {
        let registry = ImageRegistry::new();
        let key = program();
        let image = compiled();
        let weak = Arc::downgrade(&image);
        let registered = registry.insert(key.clone(), image);
        let (machine, _) = PreparedMachine::new_shared(
            registered,
            PreparedMachineOptions {
                nursery_bytes: RunOptions::default().nursery_bytes,
            },
        )
        .expect("machine installs image");
        assert_eq!(registry.entries.lock().unwrap().images.len(), 1);
        assert!(weak.upgrade().is_some(), "machine owns the live image");

        drop(machine);
        assert!(weak.upgrade().is_none(), "the registry owns no image");
        assert!(registry.lookup(&key).is_none());
        assert!(
            registry.entries.lock().unwrap().images.is_empty(),
            "dead key pruned"
        );
    }

    #[test]
    fn insert_prunes_dead_key_and_accepts_a_new_image() {
        let registry = ImageRegistry::new();
        let key = program();
        let old = registry.insert(key.clone(), compiled());
        drop(old);

        let replacement = compiled();
        let inserted = registry.insert(key.clone(), Arc::clone(&replacement));
        assert!(Arc::ptr_eq(&inserted, &replacement));
        assert_eq!(registry.entries.lock().unwrap().images.len(), 1);
        let hit = registry.lookup(&key).expect("replacement remains live");
        assert!(Arc::ptr_eq(&hit, &replacement));
    }

    #[test]
    fn indexed_lookups_eventually_prune_an_unrelated_dead_key() {
        let registry = ImageRegistry::new();
        let live_key = program();
        let dead_key = program_returning(43);
        let live = registry.insert(live_key.clone(), compiled());
        let dead = Arc::new(CompiledProgram::compile(&dead_key).expect("other fixture compiles"));
        let dead = registry.insert(dead_key, dead);
        drop(dead);
        assert_eq!(registry.entries.lock().unwrap().images.len(), 2);
        assert!(Arc::ptr_eq(&registry.lookup(&live_key).unwrap(), &live));
        assert!(Arc::ptr_eq(&registry.lookup(&live_key).unwrap(), &live));
        assert_eq!(registry.entries.lock().unwrap().images.len(), 1);
    }

    #[test]
    fn fresh_cold_keys_cannot_postpone_dead_key_collection() {
        let registry = ImageRegistry::new();
        let live_key = program();
        let live = registry.insert(live_key.clone(), compiled());
        let dead_key = program_returning(43);
        let dead = registry.insert(
            dead_key.clone(),
            Arc::new(CompiledProgram::compile(&dead_key).unwrap()),
        );
        // Both owners are live at the sweep boundary; release one afterwards.
        while registry.entries.lock().unwrap().since_sweep != 0 {
            assert!(Arc::ptr_eq(&registry.lookup(&live_key).unwrap(), &live));
        }
        drop(dead);
        for value in 44..108 {
            let key = program_returning(value);
            let image = Arc::new(CompiledProgram::compile(&key).unwrap());
            drop(registry.insert(key, image));
            assert!(registry.entries.lock().unwrap().images.len() <= 3);
        }
        assert!(!registry
            .entries
            .lock()
            .unwrap()
            .images
            .contains_key(&ImageKey::Program(dead_key.prepared().clone())));
        assert!(Arc::ptr_eq(&registry.lookup(&live_key).unwrap(), &live));
    }

    #[derive(Clone, Debug)]
    enum HistoryOp {
        Fresh(bool),
        Lookup(usize),
        CloneOwner(usize),
        Release(usize),
    }

    #[derive(Default, Debug)]
    struct LivenessCoverage {
        fresh_retained: usize,
        fresh_unretained: usize,
        live_lookups: usize,
        expired_lookups: usize,
        lookup_missing_operand: usize,
        clones: usize,
        clone_missing_operand: usize,
        clone_released_owner: usize,
        releases: usize,
        release_missing_operand: usize,
        release_released_owner: usize,
        shared_releases: usize,
        last_releases: usize,
        peak_owners: usize,
        reclaimed: usize,
    }

    fn liveness_operation() -> impl Strategy<Value = HistoryOp> {
        proptest::prop_oneof![
            proptest::arbitrary::any::<bool>().prop_map(HistoryOp::Fresh),
            (0usize..16).prop_map(HistoryOp::Lookup),
            (0usize..16).prop_map(HistoryOp::CloneOwner),
            (0usize..16).prop_map(HistoryOp::Release),
        ]
    }

    fn shared_owner_history(prefix: &[HistoryOp], cold_keys: usize) -> Vec<HistoryOp> {
        // This newly issued logical key cannot be changed by the prefix.
        // Rebuilding the core after shrinking preserves both its live lookup
        // after a shared release and its expired lookup after the last release.
        let slot = prefix
            .iter()
            .filter(|op| matches!(op, HistoryOp::Fresh(_)))
            .count();
        let mut history = prefix.to_vec();
        history.extend([
            HistoryOp::Fresh(true),
            HistoryOp::CloneOwner(slot),
            HistoryOp::Release(slot),
            HistoryOp::Lookup(slot),
            HistoryOp::Release(slot),
            HistoryOp::Lookup(slot),
            HistoryOp::CloneOwner(slot),
            HistoryOp::Release(slot),
            HistoryOp::Fresh(false),
        ]);
        // Fresh keys must not postpone collection of unrelated expired keys.
        history.extend(std::iter::repeat_n(HistoryOp::Fresh(false), cold_keys));
        history
    }

    fn replay_liveness_history(
        history: &[HistoryOp],
        coverage: &mut LivenessCoverage,
    ) -> proptest::test_runner::TestCaseResult {
        // The explicit holder vectors are the model. Weak image handles only
        // observe physical release and never supply expected ownership.
        let registry = ImageRegistry::new();
        let mut keys = Vec::new();
        let mut owners: Vec<Vec<Arc<CompiledProgram>>> = Vec::new();
        let mut images = Vec::new();
        let mut deadlines = Vec::new();
        let mut reclaimed = std::collections::BTreeSet::new();
        let mut indexed_ops = 0usize;
        for (step, op) in history.iter().enumerate() {
            match *op {
                HistoryOp::Fresh(retain) => {
                    let key = program_returning(keys.len() as i64);
                    let image = Arc::new(CompiledProgram::compile(&key).unwrap());
                    let image = registry.insert(key.clone(), image);
                    indexed_ops += 1;
                    images.push(Arc::downgrade(&image));
                    keys.push(key);
                    owners.push(if retain { vec![image] } else { vec![] });
                    deadlines.push((!retain).then_some(indexed_ops + keys.len()));
                    coverage.fresh_retained += usize::from(retain);
                    coverage.fresh_unretained += usize::from(!retain);
                    coverage.peak_owners = coverage.peak_owners.max(usize::from(retain));
                }
                HistoryOp::Lookup(slot) => {
                    if keys.is_empty() {
                        coverage.lookup_missing_operand += 1;
                    } else {
                        let slot = slot % keys.len();
                        let found = registry.lookup(&keys[slot]);
                        indexed_ops += 1;
                        if let Some(owner) = owners[slot].first() {
                            coverage.live_lookups += 1;
                            proptest::prop_assert!(
                                found
                                    .as_ref()
                                    .is_some_and(|image| Arc::ptr_eq(owner, image)),
                                "live owner is reusable at step {}: {:?}",
                                step,
                                history
                            );
                        } else {
                            coverage.expired_lookups += 1;
                            proptest::prop_assert!(
                                found.is_none(),
                                "released image retained at step {}: {:?}",
                                step,
                                history
                            );
                        }
                        // A successful lookup is a temporary strong owner. It
                        // must leave before any physical-release observation.
                        drop(found);
                    }
                }
                HistoryOp::CloneOwner(slot) => {
                    if keys.is_empty() {
                        coverage.clone_missing_operand += 1;
                    } else {
                        let slot = slot % keys.len();
                        if let Some(owner) = owners[slot].first().cloned() {
                            owners[slot].push(owner);
                            coverage.clones += 1;
                            coverage.peak_owners = coverage.peak_owners.max(owners[slot].len());
                        } else {
                            coverage.clone_released_owner += 1;
                        }
                    }
                }
                HistoryOp::Release(slot) => {
                    if keys.is_empty() {
                        coverage.release_missing_operand += 1;
                    } else {
                        let slot = slot % keys.len();
                        if owners[slot].pop().is_some() {
                            coverage.releases += 1;
                            if owners[slot].is_empty() {
                                coverage.last_releases += 1;
                                // Later fresh keys cannot extend this deadline.
                                deadlines[slot] = Some(indexed_ops + keys.len());
                            } else {
                                coverage.shared_releases += 1;
                            }
                        } else {
                            coverage.release_released_owner += 1;
                        }
                    }
                }
            }
            // Neither check calls lookup, sweeps, or retains an upgraded image.
            let entries = registry.entries.lock().unwrap();
            for (slot, key) in keys.iter().enumerate() {
                proptest::prop_assert_eq!(
                    images[slot].upgrade().is_some(),
                    !owners[slot].is_empty(),
                    "physical image lifetime at step {}, slot {}: {:?}",
                    step,
                    slot,
                    history
                );
                let entry = entries
                    .images
                    .get(&ImageKey::Program(key.prepared().clone()));
                if !owners[slot].is_empty() {
                    proptest::prop_assert!(
                        matches!(entry, Some(Entry::Ready(_))),
                        "live key {} lost at step {}: {:?}",
                        slot,
                        step,
                        history
                    );
                } else {
                    if entry.is_none() && reclaimed.insert(slot) {
                        coverage.reclaimed += 1;
                    }
                    if deadlines[slot].is_some_and(|deadline| indexed_ops >= deadline) {
                        proptest::prop_assert!(
                            entry.is_none(),
                            "dead key {} beyond liveness bound at op {}: {:?}",
                            slot,
                            indexed_ops,
                            history
                        );
                    }
                }
            }
        }
        Ok(())
    }

    #[test]
    fn owner_history_support_distinguishes_effective_operations_and_refusals() {
        let prefix = [
            HistoryOp::Lookup(0),
            HistoryOp::CloneOwner(0),
            HistoryOp::Release(0),
        ];
        let mut coverage = LivenessCoverage::default();
        replay_liveness_history(&shared_owner_history(&prefix, 8), &mut coverage).unwrap();
        assert_eq!(coverage.lookup_missing_operand, 1);
        assert_eq!(coverage.clone_missing_operand, 1);
        assert_eq!(coverage.release_missing_operand, 1);
        assert_eq!(coverage.clones, 1);
        assert_eq!(coverage.clone_released_owner, 1);
        assert_eq!(coverage.release_released_owner, 1);
        assert_eq!(coverage.shared_releases, 1);
        assert_eq!(coverage.last_releases, 1);
        assert_eq!(coverage.live_lookups, 1);
        assert_eq!(coverage.expired_lookups, 1);
        assert_eq!(coverage.peak_owners, 2);
        assert!(coverage.reclaimed > 0);
        eprintln!("image owner deterministic support: {coverage:?}");
    }

    #[test]
    fn generated_owner_histories_bound_dead_keys() {
        use proptest::test_runner::{
            contextualize_config, Config, FileFailurePersistence, TestRunner,
        };
        let mut config = Config::default();
        if let Some(path) = option_env!("TIDEPOOL_PROPTEST_REGRESSIONS") {
            config.failure_persistence = Some(Box::new(FileFailurePersistence::Direct(path)));
        }
        let mut config = contextualize_config(config);
        config.source_file = Some(file!());
        config.test_name = Some(concat!(
            module_path!(),
            "::generated_owner_histories_bound_dead_keys"
        ));
        let cases = config.cases;
        let callbacks = std::cell::Cell::new(0usize);
        let coverage = std::cell::RefCell::new(LivenessCoverage::default());
        let result = TestRunner::new(config).run(
            &(
                proptest::collection::vec(liveness_operation(), 0..40),
                8usize..24,
            ),
            |(prefix, cold_keys)| {
                callbacks.set(callbacks.get() + 1);
                replay_liveness_history(
                    &shared_owner_history(&prefix, cold_keys),
                    &mut coverage.borrow_mut(),
                )
            },
        );
        eprintln!(
            "image owner campaign configured_cases={cases} callbacks_including_replay_and_shrinking={} coverage={:?}",
            callbacks.get(),
            coverage.borrow()
        );
        result.unwrap();
    }

    // Hold the same admission a follower has while descheduled between
    // registry lookup and waiting. The compiler owns no copy on return.
    fn join_pending(registry: &ImageRegistry, key: &LinkedProgram) -> Arc<Joined> {
        let Admission::Wait(joined, _) = registry.admit(&ImageKey::Program(key.prepared().clone()))
        else {
            panic!("request did not join the elected compiler")
        };
        joined
    }

    fn consume_joined(joined: Arc<Joined>, winner: &Weak<CompiledProgram>) {
        let FlightOutcome::Ready(image) = joined.wait() else {
            panic!("waiter lost a published image");
        };
        assert!(Weak::ptr_eq(&Arc::downgrade(&image), winner));
        drop(joined);
        let (mut machine, id) = PreparedMachine::new_shared(
            image,
            PreparedMachineOptions {
                nursery_bytes: RunOptions::default().nursery_bytes,
            },
        )
        .expect("the delayed follower can still install the image");
        let result = machine
            .run_entry(
                id,
                tidepool_repr::execution_schema::ValueId(0),
                &[],
                super::super::PreparedCallOptions {
                    observation_budget: 16,
                    collect_before_observation: true,
                },
                crate::suspension::RealmId::ROOT,
            )
            .expect("execute the joined image");
        assert!(matches!(
            result.values.as_slice(),
            [tidepool_bridge::HaskellValue::Lit(
                tidepool_repr::Literal::LitInt(42)
            )]
        ));
        assert!(winner.upgrade().is_some());
        drop(machine);
        assert!(
            winner.upgrade().is_none(),
            "registry retained a retired winner"
        );
    }

    #[test]
    fn joined_request_keeps_publication_through_a_delayed_handoff() {
        let registry = ImageRegistry::new();
        let key = program();
        let mut joined = None;
        let image = registry
            .get_or_compile(&key, || {
                joined = Some(join_pending(&registry, &key));
                Ok::<_, ()>(compiled())
            })
            .unwrap();
        let winner = Arc::downgrade(&image);
        drop(image);
        consume_joined(joined.unwrap(), &winner);
        assert!(registry.lookup(&key).is_none());
    }

    #[test]
    fn an_inserted_winner_survives_the_old_producers_failure_for_joiners() {
        let registry = ImageRegistry::new();
        let key = program();
        let mut joined = None;
        let mut winner = Weak::new();
        let result = registry.get_or_compile(&key, || {
            joined = Some(join_pending(&registry, &key));
            let inserted = registry.insert(key.clone(), compiled());
            winner = Arc::downgrade(&inserted);
            Err::<Arc<CompiledProgram>, _>("producer failed after concurrent insert")
        });
        assert!(result.is_err());
        consume_joined(joined.unwrap(), &winner);
        assert!(registry.lookup(&key).is_none());
    }

    #[test]
    fn superseded_producer_cannot_pin_the_winner_or_retire_its_successor() {
        let registry = ImageRegistry::new();
        let key = program();
        let identity = ImageKey::Program(key.prepared().clone());
        let mut successor = None;
        let late = registry
            .get_or_compile(&key, || {
                let joined = join_pending(&registry, &key);
                let inserted = registry.insert(key.clone(), compiled());
                let winner = Arc::downgrade(&inserted);
                drop(inserted);
                // The last joined machine retires while this compiler is still active.
                consume_joined(joined, &winner);
                let Admission::Compile(lease, _) = registry.admit(&identity) else {
                    panic!("displaced producer kept the winner alive");
                };
                successor = Some(lease);
                Ok::<_, ()>(compiled())
            })
            .unwrap();
        assert!(
            registry.lookup(&key).is_none(),
            "late result displaced a newer compile"
        );
        let waiting = join_pending(&registry, &key);
        drop(successor);
        assert!(matches!(waiting.wait(), FlightOutcome::Abandoned));
        drop(late);
    }

    #[test]
    fn settlement_is_delivered_before_tracing() {
        use tracing_subscriber::layer::SubscriberExt;
        struct PanicOnSettlement;
        impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for PanicOnSettlement {
            fn on_event(
                &self,
                event: &tracing::Event<'_>,
                _: tracing_subscriber::layer::Context<'_, S>,
            ) {
                if event.metadata().target() == "tidepool_codegen::image_registry"
                    && event.metadata().fields().field("image_compile").is_some()
                {
                    std::panic::panic_any(PanicOnSettlement);
                }
            }
        }

        let registry = Arc::new(ImageRegistry::new());
        let key = program();
        let mut follower = None;
        let mut winner = Weak::new();
        let (send, receive) = mpsc::channel();
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let subscriber = tracing_subscriber::registry().with(PanicOnSettlement);
            tracing::subscriber::with_default(subscriber, || {
                registry.get_or_compile(&key, || {
                    let waiting = Arc::clone(&registry);
                    let other = key.clone();
                    follower = Some(std::thread::spawn(move || {
                        let image = waiting.get_or_compile(&other, || {
                            Err::<Arc<CompiledProgram>, _>("follower recompiled")
                        });
                        send.send(image).unwrap();
                    }));
                    wait_for_follower(&registry, &key);
                    let image = compiled();
                    winner = Arc::downgrade(&image);
                    Ok::<_, ()>(image)
                })
            })
        }));
        assert!(
            result.is_err_and(|panic| panic.is::<PanicOnSettlement>()),
            "the subscriber did not interrupt publication"
        );
        let image = receive
            .recv_timeout(Duration::from_secs(2))
            .expect("subscriber stranded the follower")
            .unwrap();
        follower.unwrap().join().unwrap();
        assert!(Weak::ptr_eq(&Arc::downgrade(&image), &winner));
        drop(image);
        assert!(winner.upgrade().is_none());
    }

    #[test]
    fn concurrent_requests_compile_once_and_share_the_winner() {
        let registry = Arc::new(ImageRegistry::new());
        let key = program();
        let compiles = Arc::new(AtomicUsize::new(0));
        let (started_send, started_recv) = mpsc::channel();
        let (release_send, release_recv) = mpsc::channel();
        let leader_registry = Arc::clone(&registry);
        let leader_key = key.clone();
        let leader_compiles = Arc::clone(&compiles);
        let first = std::thread::spawn(move || {
            leader_registry
                .get_or_compile(&leader_key, || {
                    leader_compiles.fetch_add(1, Ordering::SeqCst);
                    started_send.send(()).unwrap();
                    release_recv.recv().unwrap();
                    Ok::<_, ()>(compiled())
                })
                .unwrap()
        });
        started_recv.recv_timeout(Duration::from_secs(2)).unwrap();
        let follower_registry = Arc::clone(&registry);
        let follower_key = key.clone();
        let follower_compiles = Arc::clone(&compiles);
        let second = std::thread::spawn(move || {
            follower_registry
                .get_or_compile(&follower_key, || {
                    follower_compiles.fetch_add(1, Ordering::SeqCst);
                    Ok::<_, ()>(compiled())
                })
                .unwrap()
        });
        wait_for_follower(&registry, &key);
        release_send.send(()).unwrap();
        let first = first.join().unwrap();
        let second = second.join().unwrap();
        assert!(Arc::ptr_eq(&first, &second));
        assert_eq!(compiles.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn nonblocking_insert_wins_over_an_in_flight_compile() {
        let registry = Arc::new(ImageRegistry::new());
        let key = program();
        let (started_send, started_recv) = mpsc::channel();
        let (release_send, release_recv) = mpsc::channel();
        let leader_registry = Arc::clone(&registry);
        let leader_key = key.clone();
        let leader = std::thread::spawn(move || {
            leader_registry
                .get_or_compile(&leader_key, || {
                    started_send.send(()).unwrap();
                    release_recv.recv().unwrap();
                    Ok::<_, ()>(compiled())
                })
                .unwrap()
        });
        started_recv.recv_timeout(Duration::from_secs(2)).unwrap();
        let inserted = registry.insert(key.clone(), compiled());
        release_send.send(()).unwrap();
        let elected = leader.join().unwrap();
        assert!(Arc::ptr_eq(&inserted, &elected));
        assert!(Arc::ptr_eq(&inserted, &registry.lookup(&key).unwrap()));
    }

    #[test]
    fn panicked_compiler_wakes_follower_to_retry() {
        let registry = Arc::new(ImageRegistry::new());
        let key = program();
        let (started_send, started_recv) = mpsc::channel();
        let (release_send, release_recv) = mpsc::channel();
        let leader_registry = Arc::clone(&registry);
        let leader_key = key.clone();
        let leader = std::thread::spawn(move || {
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                leader_registry.get_or_compile(
                    &leader_key,
                    || -> Result<Arc<CompiledProgram>, ()> {
                        started_send.send(()).unwrap();
                        release_recv.recv().unwrap();
                        panic!("injected compiler panic");
                    },
                )
            }))
        });
        started_recv.recv_timeout(Duration::from_secs(2)).unwrap();
        let (result_send, result_recv) = mpsc::channel();
        let follower_registry = Arc::clone(&registry);
        let follower_key = key.clone();
        let follower = std::thread::spawn(move || {
            let image = follower_registry
                .get_or_compile(&follower_key, || Ok::<_, ()>(compiled()))
                .unwrap();
            result_send.send(image).unwrap();
        });
        wait_for_follower(&registry, &key);
        release_send.send(()).unwrap();
        assert!(leader.join().unwrap().is_err());
        assert!(result_recv.recv_timeout(Duration::from_secs(2)).is_ok());
        follower.join().unwrap();
    }

    #[test]
    fn failed_compiler_wakes_follower_to_retry() {
        let registry = Arc::new(ImageRegistry::new());
        let key = program();
        let (started_send, started_recv) = mpsc::channel();
        let (release_send, release_recv) = mpsc::channel();
        let leader_registry = Arc::clone(&registry);
        let leader_key = key.clone();
        let leader = std::thread::spawn(move || {
            leader_registry.get_or_compile(&leader_key, || {
                started_send.send(()).unwrap();
                release_recv.recv().unwrap();
                Err::<Arc<CompiledProgram>, _>("injected compile error")
            })
        });
        started_recv.recv_timeout(Duration::from_secs(2)).unwrap();
        let (result_send, result_recv) = mpsc::channel();
        let follower_registry = Arc::clone(&registry);
        let follower_key = key.clone();
        let follower = std::thread::spawn(move || {
            let image = follower_registry
                .get_or_compile(&follower_key, || Ok::<_, &'static str>(compiled()))
                .unwrap();
            result_send.send(image).unwrap();
        });
        wait_for_follower(&registry, &key);
        release_send.send(()).unwrap();
        assert!(leader.join().unwrap().is_err());
        assert!(result_recv.recv_timeout(Duration::from_secs(2)).is_ok());
        follower.join().unwrap();
    }
}

#[cfg(test)]
#[path = "image_registry/cost_tests.rs"]
mod cost_tests;
