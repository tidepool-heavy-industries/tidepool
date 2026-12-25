//! Command-tree admission and cgroup custody. Control processes stay outside the pool.
mod journal;
mod queue;
pub mod service;
pub use service::CommandResourceClient;

use journal::{EventKind as JournalEvent, Journal, TerminalDisposition};
use parking_lot::Mutex;
use queue::{CommandRequest, Queue};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use tidepool_atomic_write::DirectoryAnchor;
use tokio::sync::watch;

/// Verified facade run identity paired with the epoch issued under its host lease.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommandRunIdentity {
    run: String,
    host_epoch: u64,
}
impl CommandRunIdentity {
    pub fn new(run: String, host_epoch: u64) -> std::io::Result<Self> {
        if !valid_key(&run) || host_epoch == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "invalid command run identity",
            ));
        }
        Ok(Self { run, host_epoch })
    }
    fn validate(&self) -> std::io::Result<()> {
        Self::new(self.run.clone(), self.host_epoch).map(|_| ())
    }
}

/// Actor identity supplied by the facade's actual ActorRef, without an actor dependency.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommandActorIdentity {
    id: u64,
    incarnation: u64,
}
impl CommandActorIdentity {
    pub const fn new(id: u64, incarnation: u64) -> Self {
        Self { id, incarnation }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CommandProducerIdentity {
    run: CommandRunIdentity,
    actor: CommandActorIdentity,
}
impl CommandProducerIdentity {
    fn key(&self) -> String {
        format!(
            "{}-e{}-a{}-i{}",
            self.run.run, self.run.host_epoch, self.actor.id, self.actor.incarnation
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum ProducerState {
    Open,
    Retiring,
    Sealed,
}

#[derive(Clone, Debug)]
struct ProducerRecord {
    identity: CommandProducerIdentity,
    state: ProducerState,
}

pub const MIB: u64 = 1024 * 1024;
pub const GIB: u64 = 1024 * MIB;
pub const NATIVE_COMMAND_BYTES: u64 = 256 * MIB;

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct CommandResourcePolicy {
    pub general_bytes: u64,
    pub protected_bytes: u64,
    pub swap_max_bytes: u64,
    pub nix_memory_bytes: u64,
    pub machine_headroom_bytes: u64,
    pub actor_start_bytes: u64,
    pub actor_start_timeout_seconds: u64,
}
impl Default for CommandResourcePolicy {
    fn default() -> Self {
        Self {
            general_bytes: 8 * GIB,
            protected_bytes: 512 * MIB,
            swap_max_bytes: GIB,
            nix_memory_bytes: 8 * GIB,
            machine_headroom_bytes: 6 * GIB,
            actor_start_bytes: GIB,
            actor_start_timeout_seconds: 300,
        }
    }
}
impl CommandResourcePolicy {
    pub fn capacity(&self) -> u64 {
        self.general_bytes.saturating_add(self.protected_bytes)
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.general_bytes == 0
            || self.actor_start_bytes == 0
            || self.actor_start_timeout_seconds == 0
        {
            return Err("invalid command resource limits".into());
        }
        self.general_bytes
            .checked_add(self.protected_bytes)
            .and_then(|n| n.checked_add(self.machine_headroom_bytes))
            .and_then(|n| n.checked_add(self.actor_start_bytes))
            .and_then(|n| n.checked_add(self.nix_memory_bytes))
            .ok_or("command resource limits overflow")?;
        Ok(())
    }
}
/// Memory short by `needed - (available - pending)`. Formats in GiB for logs and errors.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AdmissionShortfall {
    available: u64,
    pending: u64,
    headroom: u64,
    start: u64,
}
impl AdmissionShortfall {
    fn needed(&self) -> u64 {
        self.headroom + self.start
    }
}
impl std::fmt::Display for AdmissionShortfall {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        fn gib(bytes: u64) -> f64 {
            bytes as f64 / GIB as f64
        }
        write!(
            f,
            "{:.1} GiB available after {:.1} GiB pending actor starts; \
             {:.1} GiB needed ({:.1} GiB headroom + {:.1} GiB start)",
            gib(self.available.saturating_sub(self.pending)),
            gib(self.pending),
            gib(self.needed()),
            gib(self.headroom),
            gib(self.start),
        )
    }
}

/// Pure admission rule: only memory actually available counts, minus what other
/// pending actor starts have already claimed. Idle command/nix pool budget is not
/// reserved against — the pools stay capped by their own cgroup limits.
fn actor_start_decision(
    policy: &CommandResourcePolicy,
    available: u64,
    pending: u64,
) -> Result<(), AdmissionShortfall> {
    let needed = policy.machine_headroom_bytes + policy.actor_start_bytes;
    if available.saturating_sub(pending) >= needed {
        Ok(())
    } else {
        Err(AdmissionShortfall {
            available,
            pending,
            headroom: policy.machine_headroom_bytes,
            start: policy.actor_start_bytes,
        })
    }
}

/// A kill is visible before the last process leaves the command allocation.
/// Older v2 services report only the kill, so absence of this field cannot
/// confirm release. A durable terminal row has its own proof of release.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OomCleanup {
    #[default]
    Unreported,
    Released,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum CommandResourceStatus {
    Queued,
    Admitted {
        cgroup: PathBuf,
    },
    Running,
    Completed,
    /// A distinct tag keeps older clients from accepting a still populated
    /// allocation as a clean terminal OOM.
    DrainingAfterOom,
    ResourceExhausted {
        #[serde(default)]
        cleanup: OomCleanup,
    },
    CancelledBeforeStart,
    Cancelled,
    CleanupUnconfirmed {
        detail: String,
    },
    /// Durable identity fence retained after detailed terminal evidence was acknowledged.
    Retired,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandResourceObservation {
    pub active: usize,
    pub historical: usize,
    pub retained_allocations: usize,
    pub cleanup_failures: usize,
    pub sealed_producers: usize,
    pub process_count: Option<u64>,
    pub memory_bytes: Option<u64>,
    pub memory_pressure_avg10_micros: Option<u64>,
    pub cpu_usage_micros: Option<u64>,
    pub io_read_bytes: Option<u64>,
    pub io_write_bytes: Option<u64>,
}
impl CommandResourceStatus {
    pub fn is_queued(&self) -> bool {
        matches!(self, Self::Queued)
    }
}
/// Issued grants may have escaped to a launcher. Unissued allocations never
/// authorized a process, but their exact directory remains owned until removal.
#[derive(Clone, Debug)]
enum AllocationCustody {
    Issued(PathBuf),
    Unissued { directory: PathBuf, failure: String },
}
impl AllocationCustody {
    fn directory(&self) -> &PathBuf {
        match self {
            Self::Issued(directory) | Self::Unissued { directory, .. } => directory,
        }
    }
}

#[derive(Debug)]
enum SetupFailure {
    Unallocated(std::io::Error),
    Retained {
        directory: PathBuf,
        setup: std::io::Error,
        cleanup: std::io::Error,
    },
}
impl From<std::io::Error> for SetupFailure {
    fn from(error: std::io::Error) -> Self {
        Self::Unallocated(error)
    }
}

struct Entry {
    status: watch::Sender<CommandResourceStatus>,
    bytes: Option<u64>,
    allocation: Option<AllocationCustody>,
    started: bool,
    cancellation_requested: bool,
}
impl Entry {
    fn new(status: CommandResourceStatus, bytes: Option<u64>) -> Self {
        Self {
            status: watch::channel(status).0,
            bytes,
            allocation: None,
            started: false,
            cancellation_requested: false,
        }
    }

    fn directory(&self) -> Option<&PathBuf> {
        self.allocation.as_ref().map(AllocationCustody::directory)
    }

    fn current(&self) -> CommandResourceStatus {
        self.status.borrow().clone()
    }
}
struct State {
    orphan_custody: HashMap<PathBuf, u64>,
    entries: HashMap<CommandKey, Entry>,
    active: HashSet<CommandKey>,
    cleanup_failures: HashSet<CommandKey>,
    retained_allocations: HashSet<CommandKey>,
    queue: Queue,
    sealed_producers: HashSet<String>,
    run_epochs: HashMap<String, u64>,
    producers: HashMap<String, ProducerRecord>,
    acknowledged: HashSet<CommandKey>,
}

impl State {
    fn refresh_observation_indexes(&mut self, key: &CommandKey) {
        let Some(entry) = self.entries.get(key) else {
            self.cleanup_failures.remove(key);
            self.retained_allocations.remove(key);
            return;
        };
        if matches!(
            entry.current(),
            CommandResourceStatus::CleanupUnconfirmed { .. }
        ) {
            self.cleanup_failures.insert(key.clone());
        } else {
            self.cleanup_failures.remove(key);
        }
        if entry.allocation.is_some() {
            self.retained_allocations.insert(key.clone());
        } else {
            self.retained_allocations.remove(key);
        }
    }

    fn insert_entry(&mut self, key: CommandKey, entry: Entry, active: bool) {
        self.entries.insert(key.clone(), entry);
        if active {
            self.active.insert(key.clone());
        }
        self.refresh_observation_indexes(&key);
    }

    /// Update one command and its observation indexes under the state lock.
    /// These indexes keep periodic observations independent of retained history.
    fn update_entry(&mut self, key: &CommandKey, update: impl FnOnce(&mut Entry)) {
        #[expect(
            clippy::expect_used,
            reason = "every state transition retains its command identity"
        )]
        update(
            self.entries
                .get_mut(key)
                .expect("command state transition requires retained entry"),
        );
        self.refresh_observation_indexes(key);
    }

    fn set_status(&mut self, key: &CommandKey, status: CommandResourceStatus) {
        self.update_entry(key, |entry| {
            entry.status.send_replace(status);
        });
    }

    fn acknowledge(&mut self, key: &CommandKey) {
        self.set_status(key, CommandResourceStatus::Retired);
        self.acknowledged.insert(key.clone());
    }

    fn retain_unissued(&mut self, key: &CommandKey, directory: PathBuf, failure: String) {
        self.release_active(key);
        self.update_entry(key, |entry| {
            entry
                .status
                .send_replace(CommandResourceStatus::CleanupUnconfirmed {
                    detail: failure.clone(),
                });
            entry.allocation = Some(AllocationCustody::Unissued { directory, failure });
        });
    }

    fn release_active(&mut self, key: &CommandKey) {
        self.queue.release(key);
        self.active.remove(key);
    }
}

pub struct CommandResources {
    root: PathBuf,
    actor_slice: PathBuf,
    policy: CommandResourcePolicy,
    state: Mutex<State>,
    journal: Mutex<Journal>,
    actor_starts: Mutex<u64>,
    #[cfg(test)]
    fail_next_allocation_cleanup: std::sync::atomic::AtomicBool,
    #[cfg(test)]
    fail_next_control_write: Mutex<Option<&'static str>>,
}
fn io_error(message: impl Into<String>) -> std::io::Error {
    std::io::Error::other(message.into())
}
/// Best-effort, cheaply-knowable naming of the compile daemons most likely to
/// be holding the RSS that starved this admission — the persistent extractor
/// daemon and its GHC workers, whether this run's own or another run's/the
/// shared test daemon's. Pure diagnostic: never changes the admission
/// decision, never blocks meaningfully (one `/proc` walk, best-effort reads),
/// and silently reports nothing rather than erroring when `/proc` layout is
/// unavailable or a process disappears mid-read.
fn competing_daemon_hint() -> Option<String> {
    competing_daemon_hint_under(Path::new("/proc"))
}

/// `proc_root` is `/proc` in production and a synthetic directory in tests —
/// this function reads only the `<pid>/cmdline` and `<pid>/status` shape it
/// needs, so a test can build exactly that shape without a real process.
fn competing_daemon_hint_under(proc_root: &Path) -> Option<String> {
    let mut hits: Vec<(u64, String)> = Vec::new();
    for entry in std::fs::read_dir(proc_root).ok()?.flatten() {
        let pid = entry.file_name();
        let Some(pid) = pid.to_str() else { continue };
        if pid.is_empty() || !pid.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let Ok(cmdline) = std::fs::read(entry.path().join("cmdline")) else {
            continue;
        };
        let cmdline = String::from_utf8_lossy(&cmdline).replace('\0', " ");
        let cmdline = cmdline.trim();
        let label = if cmdline.contains("tidepool-extract-worker") {
            "tidepool-extract-worker"
        } else if cmdline.contains("tidepool-extract") {
            "tidepool-extract"
        } else {
            continue;
        };
        let Ok(status) = std::fs::read_to_string(entry.path().join("status")) else {
            continue;
        };
        let Some(rss_kib) = status.lines().find_map(|line| {
            line.strip_prefix("VmRSS:")
                .and_then(|rest| rest.split_whitespace().next())
                .and_then(|value| value.parse::<u64>().ok())
        }) else {
            continue;
        };
        hits.push((rss_kib * 1024, format!("{label} (pid {pid})")));
    }
    if hits.is_empty() {
        return None;
    }
    hits.sort_unstable_by(|a, b| b.0.cmp(&a.0));
    let total: u64 = hits.iter().map(|(bytes, _)| *bytes).sum();
    let detail = hits
        .iter()
        .map(|(bytes, label)| format!("{label} {:.1} GiB", *bytes as f64 / GIB as f64))
        .collect::<Vec<_>>()
        .join(", ");
    Some(format!(
        "{:.1} GiB held by compile daemons: {detail}",
        total as f64 / GIB as f64
    ))
}
fn read_counter(path: &Path, key: &str) -> std::io::Result<u64> {
    std::fs::read_to_string(path)?
        .lines()
        .find_map(|line| {
            let (k, v) = line.split_once(' ')?;
            (k == key)
                .then(|| v.split_whitespace().next()?.parse().ok())
                .flatten()
        })
        .ok_or_else(|| io_error(format!("missing {key} in {}", path.display())))
}
fn read_scalar(path: &Path) -> std::io::Result<u64> {
    std::fs::read_to_string(path)?
        .trim()
        .parse()
        .map_err(|_| io_error(format!("invalid counter in {}", path.display())))
}
fn read_memory_limit(path: &Path) -> std::io::Result<Option<u64>> {
    let value = std::fs::read_to_string(path)
        .map_err(|error| io_error(format!("read {}: {error}", path.display())))?;
    let value = value.trim();
    if value == "max" {
        Ok(None)
    } else {
        value
            .parse()
            .map(Some)
            .map_err(|_| io_error(format!("invalid memory limit in {}", path.display())))
    }
}

#[derive(Clone, Copy)]
enum MemoryLimitKind {
    High,
    Max,
}
impl MemoryLimitKind {
    fn file_name(self) -> &'static str {
        match self {
            Self::High => "memory.high",
            Self::Max => "memory.max",
        }
    }
}

struct ActorMemoryCapacity {
    group: PathBuf,
    kind: MemoryLimitKind,
    limit: u64,
    current: u64,
    remaining: u64,
}

/// The service is placed beneath the same slice as actor scopes. A limit on
/// any ancestor constrains that slice too; command-pool children are excluded.
fn actor_slice_available(slice: &Path) -> std::io::Result<ActorMemoryCapacity> {
    let cgroup_root = Path::new("/sys/fs/cgroup");
    if !slice.starts_with(cgroup_root) || slice == cgroup_root {
        return Err(io_error("actor slice is outside the cgroup hierarchy"));
    }
    let mut available: Option<ActorMemoryCapacity> = None;
    // The v2 root has no memory controller limit files of its own.
    for group in slice.ancestors().take_while(|group| *group != cgroup_root) {
        let high = read_memory_limit(&group.join("memory.high"))?;
        let max = read_memory_limit(&group.join("memory.max"))?;
        if high.is_some() || max.is_some() {
            let current_path = group.join("memory.current");
            let current = read_scalar(&current_path)
                .map_err(|error| io_error(format!("read {}: {error}", current_path.display())))?;
            for (kind, limit) in [(MemoryLimitKind::High, high), (MemoryLimitKind::Max, max)] {
                if let Some(limit) = limit {
                    let remaining = limit.saturating_sub(current);
                    if available
                        .as_ref()
                        .is_none_or(|capacity| remaining < capacity.remaining)
                    {
                        available = Some(ActorMemoryCapacity {
                            group: group.to_path_buf(),
                            kind,
                            limit,
                            current,
                            remaining,
                        });
                    }
                }
            }
        }
    }
    available.ok_or_else(|| {
        io_error(format!(
            "actor slice and ancestors have no finite memory.high or memory.max: {}",
            slice.display()
        ))
    })
}
fn read_pressure_avg10(path: &Path) -> std::io::Result<u64> {
    let text = std::fs::read_to_string(path)?;
    let value = text
        .lines()
        .find(|line| line.starts_with("some "))
        .and_then(|line| {
            line.split_whitespace()
                .find_map(|field| field.strip_prefix("avg10="))
        })
        .and_then(|value| value.parse::<f64>().ok())
        .ok_or_else(|| io_error(format!("invalid pressure data in {}", path.display())))?;
    Ok((value * 1_000_000.0).round() as u64)
}
fn read_io_bytes(path: &Path) -> std::io::Result<(u64, u64)> {
    let mut read = 0_u64;
    let mut write = 0_u64;
    for line in std::fs::read_to_string(path)?.lines() {
        for field in line.split_whitespace().skip(1) {
            if let Some(value) = field.strip_prefix("rbytes=") {
                read = read.saturating_add(value.parse::<u64>().unwrap_or(0));
            } else if let Some(value) = field.strip_prefix("wbytes=") {
                write = write.saturating_add(value.parse::<u64>().unwrap_or(0));
            }
        }
    }
    Ok((read, write))
}
fn bounded_process_count(root: &Path, limit: usize) -> std::io::Result<u64> {
    let mut count = 0_u64;
    let mut visited = 0_usize;
    let mut pending = vec![root.to_path_buf()];
    while let Some(directory) = pending.pop() {
        visited += 1;
        if visited > limit {
            return Err(io_error(
                "command cgroup observation exceeds directory limit",
            ));
        }
        count = count.saturating_add(
            std::fs::read_to_string(directory.join("cgroup.procs"))?
                .lines()
                .count() as u64,
        );
        for entry in std::fs::read_dir(directory)? {
            let entry = entry?;
            if entry.file_type()?.is_dir() {
                pending.push(entry.path());
            }
        }
    }
    Ok(count)
}
fn valid_key(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= 160
        && key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}
/// One admitted command within the exact resource producer that issued it.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct CommandKey {
    producer: String,
    command: String,
}
fn validate_key(actor: &str, id: &str) -> std::io::Result<CommandKey> {
    if !valid_key(actor) || !valid_key(id) {
        return Err(io_error("invalid command identity"));
    }
    Ok(CommandKey {
        producer: actor.into(),
        command: id.into(),
    })
}
fn open_cgroup_directory(path: &Path) -> std::io::Result<bool> {
    match std::fs::create_dir(path) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            let metadata = std::fs::symlink_metadata(path)?;
            if !metadata.is_dir() || metadata.file_type().is_symlink() {
                return Err(io_error("existing delegation is not a cgroup directory"));
            }
            Ok(false)
        }
        Err(error) => Err(error),
    }
}

fn prepare_delegation(
    parent: &Path,
    policy: &CommandResourcePolicy,
    reopen: bool,
) -> std::io::Result<PathBuf> {
    let control = parent.join("control");
    open_cgroup_directory(&control)?;
    std::fs::write(control.join("cgroup.procs"), std::process::id().to_string())?;
    std::fs::write(parent.join("cgroup.subtree_control"), "+memory")?;
    let root = parent.join("commands");
    if open_cgroup_directory(&root)? {
        std::fs::write(root.join("memory.max"), policy.capacity().to_string())?;
        std::fs::write(
            root.join("memory.swap.max"),
            policy.swap_max_bytes.to_string(),
        )?;
        std::fs::write(root.join("cgroup.subtree_control"), "+memory")?;
    } else {
        if !reopen {
            return Err(io_error(
                "existing command delegation requires a durable ownership journal",
            ));
        }
        for (name, expected) in [
            ("memory.max", policy.capacity()),
            ("memory.swap.max", policy.swap_max_bytes),
        ] {
            if read_scalar(&root.join(name))? != expected {
                return Err(io_error(format!(
                    "existing command delegation {name} differs from policy"
                )));
            }
        }
        let controllers = std::fs::read_to_string(root.join("cgroup.subtree_control"))?;
        if !controllers
            .split_whitespace()
            .any(|controller| controller == "memory")
        {
            return Err(io_error(
                "existing command delegation has no memory controller",
            ));
        }
    }
    Ok(root)
}

impl CommandResources {
    /// Create the sole resource owner inside a fresh delegated systemd scope.
    pub fn delegated(policy: CommandResourcePolicy) -> std::io::Result<Arc<Self>> {
        Self::delegated_inner(policy, None)
    }

    /// Open the durable owner used by the per-user resource service.
    pub fn delegated_with_journal(
        policy: CommandResourcePolicy,
        anchor: &DirectoryAnchor,
        relative_journal: impl AsRef<Path>,
    ) -> std::io::Result<Arc<Self>> {
        anchor.resolve(relative_journal.as_ref())?;
        Self::delegated_inner(
            policy,
            Some((anchor.clone(), relative_journal.as_ref().to_path_buf())),
        )
    }

    fn delegated_inner(
        policy: CommandResourcePolicy,
        journal_scope: Option<(DirectoryAnchor, PathBuf)>,
    ) -> std::io::Result<Arc<Self>> {
        policy.validate().map_err(io_error)?;
        let membership = std::fs::read_to_string("/proc/self/cgroup")?;
        let relative = membership
            .lines()
            .find_map(|l| l.strip_prefix("0::/"))
            .ok_or_else(|| io_error("cgroup v2 delegation required"))?;
        if relative.split('/').any(|p| p == "..") {
            return Err(io_error("invalid cgroup membership"));
        }
        let parent = Path::new("/sys/fs/cgroup").join(relative);
        let actor_slice = parent
            .ancestors()
            .find(|group| {
                group
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.ends_with(".slice"))
            })
            .ok_or_else(|| io_error("resource service is outside an actor slice"))?
            .to_path_buf();
        let root = prepare_delegation(&parent, &policy, journal_scope.is_some())?;
        let (journal, events) = match journal_scope {
            Some((anchor, relative_file)) => Journal::open(&anchor, relative_file)?,
            None => (Journal::ephemeral(), Vec::new()),
        };
        let owner = Arc::new(Self {
            root,
            actor_slice,
            state: Mutex::new(State {
                entries: HashMap::new(),
                orphan_custody: HashMap::new(),
                active: HashSet::new(),
                cleanup_failures: HashSet::new(),
                retained_allocations: HashSet::new(),
                queue: Queue::new(
                    policy.general_bytes,
                    policy.protected_bytes,
                    NATIVE_COMMAND_BYTES,
                ),
                sealed_producers: HashSet::new(),
                run_epochs: HashMap::new(),
                producers: HashMap::new(),
                acknowledged: HashSet::new(),
            }),
            journal: Mutex::new(journal),
            policy,
            actor_starts: Mutex::new(0),
            #[cfg(test)]
            fail_next_allocation_cleanup: std::sync::atomic::AtomicBool::new(false),
            #[cfg(test)]
            fail_next_control_write: Mutex::new(None),
        });
        owner.reconcile(events)?;
        let weak = Arc::downgrade(&owner);
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_millis(100)).await;
                let Some(owner) = weak.upgrade() else { break };
                owner.observe();
            }
        });
        Ok(owner)
    }

    fn reconcile(&self, events: Vec<JournalEvent>) -> std::io::Result<()> {
        let mut state = self.state.lock();
        for event in events {
            match event {
                JournalEvent::EpochFence { identity } => {
                    identity.validate()?;
                    if state
                        .run_epochs
                        .get(&identity.run)
                        .is_some_and(|epoch| *epoch >= identity.host_epoch)
                    {
                        return Err(io_error("non-increasing resource host epoch"));
                    }
                    state
                        .run_epochs
                        .insert(identity.run.clone(), identity.host_epoch);
                    for record in state.producers.values_mut() {
                        if record.identity.run.run == identity.run
                            && record.identity.run.host_epoch < identity.host_epoch
                            && record.state == ProducerState::Open
                        {
                            record.state = ProducerState::Retiring;
                        }
                    }
                }
                JournalEvent::ProducerOpened { identity } => {
                    identity.run.validate()?;
                    if state.run_epochs.get(&identity.run.run) != Some(&identity.run.host_epoch)
                        || state.producers.contains_key(&identity.key())
                    {
                        return Err(io_error("invalid producer opening"));
                    }
                    state.producers.insert(
                        identity.key(),
                        ProducerRecord {
                            identity,
                            state: ProducerState::Open,
                        },
                    );
                }
                JournalEvent::ProducerRetiring { producer } => {
                    let record = state
                        .producers
                        .get_mut(&producer)
                        .ok_or_else(|| io_error("unknown retiring producer"))?;
                    if record.state == ProducerState::Sealed {
                        return Err(io_error("retirement follows seal"));
                    }
                    record.state = ProducerState::Retiring;
                }
                JournalEvent::OrphanCustody {
                    allocation,
                    requested_bytes,
                } => {
                    let directory = journal::allocation_path(&self.root, &allocation)?;
                    if state
                        .orphan_custody
                        .insert(directory, requested_bytes)
                        .is_some()
                    {
                        return Err(io_error("duplicate orphan custody"));
                    }
                }
                JournalEvent::OrphanReleased { allocation } => {
                    let directory = journal::allocation_path(&self.root, &allocation)?;
                    if state.orphan_custody.remove(&directory).is_none() {
                        return Err(io_error("orphan release without custody"));
                    }
                }
                JournalEvent::Admission {
                    producer,
                    actor,
                    command,
                    requested_bytes,
                } => {
                    let key = validate_key(&actor, &command)?;
                    if producer != actor {
                        return Err(io_error("unsupported recovered producer identity"));
                    }
                    if state.sealed_producers.contains(&producer) {
                        return Err(io_error("admission follows durable producer seal"));
                    }
                    if let Some(entry) = state.entries.get(&key) {
                        if entry.bytes != Some(requested_bytes) {
                            return Err(io_error(
                                "command identity was reused with changed parameters",
                            ));
                        }
                    } else {
                        state.insert_entry(
                            key.clone(),
                            Entry::new(CommandResourceStatus::Queued, Some(requested_bytes)),
                            true,
                        );
                        state.queue.push(CommandRequest {
                            key,
                            requested_bytes,
                        });
                    }
                }
                JournalEvent::CancellationRequested {
                    producer,
                    actor,
                    command,
                } => {
                    if producer != actor {
                        return Err(io_error("unsupported cancellation producer identity"));
                    }
                    let key = validate_key(&actor, &command)?;
                    if !state.entries.contains_key(&key) {
                        return Err(io_error("cancellation request without admission"));
                    }
                    state.update_entry(&key, |entry| entry.cancellation_requested = true);
                }
                JournalEvent::CancellationFence {
                    producer,
                    actor,
                    command,
                } => {
                    if producer != actor {
                        return Err(io_error("unsupported recovered producer identity"));
                    }
                    let key = validate_key(&actor, &command)?;
                    if state.entries.contains_key(&key) {
                        return Err(io_error("cancellation fence follows command admission"));
                    }
                    state.insert_entry(
                        key,
                        Entry::new(CommandResourceStatus::CancelledBeforeStart, None),
                        false,
                    );
                }
                JournalEvent::Allocation {
                    producer,
                    actor,
                    command,
                    requested_bytes,
                    allocation,
                } => {
                    let key = validate_key(&actor, &command)?;
                    if producer != actor {
                        return Err(io_error("unsupported recovered producer identity"));
                    }
                    let directory = journal::allocation_path(&self.root, &allocation)?;
                    let entry = state
                        .entries
                        .get(&key)
                        .ok_or_else(|| io_error("allocation without admission intent"))?;
                    if entry.bytes != Some(requested_bytes) {
                        return Err(io_error("allocation budget differs from admission intent"));
                    }
                    state.update_entry(&key, |entry| {
                        entry.allocation = Some(AllocationCustody::Issued(directory.clone()));
                        entry
                            .status
                            .send_replace(CommandResourceStatus::Admitted { cgroup: directory });
                    });
                    state
                        .queue
                        .recover_active(CommandRequest {
                            key,
                            requested_bytes,
                        })
                        .map_err(io_error)?;
                }
                JournalEvent::Started {
                    producer,
                    actor,
                    command,
                } => {
                    if producer != actor {
                        return Err(io_error("unsupported recovered producer identity"));
                    }
                    let key = validate_key(&actor, &command)?;
                    if !state.entries.contains_key(&key) {
                        return Err(io_error("start without allocation"));
                    }
                    state.update_entry(&key, |entry| {
                        entry.started = true;
                        entry.status.send_replace(CommandResourceStatus::Running);
                    });
                }
                JournalEvent::Terminal {
                    producer,
                    actor,
                    command,
                    disposition,
                } => {
                    if producer != actor {
                        return Err(io_error("unsupported recovered producer identity"));
                    }
                    let key = validate_key(&actor, &command)?;
                    if !state.entries.contains_key(&key) {
                        return Err(io_error("terminal disposition without admission"));
                    }
                    state.update_entry(&key, |entry| {
                        entry.allocation = None;
                        entry.status.send_replace(disposition.into());
                    });
                    state.release_active(&key);
                }
                JournalEvent::ProducerSealed { producer } => {
                    if state.active.iter().any(|key| key.producer == producer) {
                        return Err(io_error("producer was sealed with active commands"));
                    }
                    let retired = state
                        .entries
                        .keys()
                        .filter(|key| key.producer == producer)
                        .cloned()
                        .collect::<Vec<_>>();
                    for key in retired {
                        state.acknowledge(&key);
                    }
                    if let Some(record) = state.producers.get_mut(&producer) {
                        record.state = ProducerState::Sealed;
                    }
                    state.sealed_producers.insert(producer);
                }
                JournalEvent::Acknowledged {
                    producer,
                    actor,
                    command,
                } => {
                    if producer != actor {
                        return Err(io_error("unsupported recovered producer identity"));
                    }
                    let key = validate_key(&actor, &command)?;
                    if state.active.contains(&key) {
                        return Err(io_error("acknowledgment of active command"));
                    }
                    if !state.entries.contains_key(&key) {
                        return Err(io_error("acknowledgment without admission"));
                    }
                    state.acknowledge(&key);
                }
            }
        }

        let incomplete = state
            .entries
            .iter()
            .filter_map(|(key, entry)| {
                (entry.current().is_queued() && entry.allocation.is_none()).then_some(key.clone())
            })
            .collect::<Vec<_>>();
        for key in incomplete {
            let directory = self.root.join(&key.producer).join(&key.command);
            match std::fs::metadata(&directory) {
                Ok(metadata) if metadata.is_dir() => {
                    state.retain_unissued(
                        &key,
                        directory,
                        "admission has an allocation without a published launch grant".into(),
                    );
                }
                Ok(_) => return Err(io_error("admission allocation is not a directory")),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
        }

        let mut known_directories = state
            .entries
            .values()
            .filter_map(|entry| entry.directory().cloned())
            .collect::<HashSet<_>>();
        let recorded = state
            .entries
            .iter()
            .filter_map(|(key, entry)| match &entry.allocation {
                Some(AllocationCustody::Issued(directory)) => {
                    Some((key.clone(), directory.clone(), entry.started))
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        for (key, directory, started) in recorded {
            known_directories.insert(directory.clone());
            if !directory.is_dir() {
                state.set_status(
                    &key,
                    CommandResourceStatus::CleanupUnconfirmed {
                        detail: "recorded allocation is missing after resource-service restart"
                            .into(),
                    },
                );
                continue;
            }
            let populated = read_counter(&directory.join("cgroup.events"), "populated")?;
            if populated > 0 {
                state.set_status(&key, CommandResourceStatus::Running);
            } else if started {
                state.set_status(
                    &key,
                    CommandResourceStatus::CleanupUnconfirmed {
                        detail: "started allocation was empty at recovery; completion is unproven"
                            .into(),
                    },
                );
            } else {
                tracing::warn!(actor = %key.producer, command = %key.command,
                    "fencing unpublished command launch during recovery");
            }
        }

        if known_directories
            .iter()
            .any(|directory| state.orphan_custody.contains_key(directory))
        {
            return Err(io_error("allocation has both admitted and orphan custody"));
        }
        // Bound startup filesystem work before publishing the service endpoint.
        // This is a runaway-tree safeguard, not a command admission capacity.
        const RECOVERY_DIRECTORY_SCAN_LIMIT: usize = 4096;
        let mut inspected = 0usize;
        for actor in std::fs::read_dir(&self.root)? {
            inspected += 1;
            if inspected > RECOVERY_DIRECTORY_SCAN_LIMIT {
                return Err(io_error(format!("command recovery inspected {inspected} directories; limit is {RECOVERY_DIRECTORY_SCAN_LIMIT}")));
            }
            let actor = actor?;
            if !actor.file_type()?.is_dir() {
                continue;
            }
            for command in std::fs::read_dir(actor.path())? {
                inspected += 1;
                if inspected > RECOVERY_DIRECTORY_SCAN_LIMIT {
                    return Err(io_error(format!("command recovery inspected {inspected} directories; limit is {RECOVERY_DIRECTORY_SCAN_LIMIT}")));
                }
                let command = command?;
                if !command.file_type()?.is_dir() || known_directories.contains(&command.path()) {
                    continue;
                }
                let directory = command.path();
                if state.orphan_custody.contains_key(&directory) {
                    continue;
                }
                let bytes = std::fs::read_to_string(directory.join("memory.max"))?
                    .trim()
                    .parse::<u64>()
                    .map_err(|_| io_error("orphaned allocation has invalid memory.max"))?;
                let allocation = directory
                    .strip_prefix(&self.root)
                    .map_err(|error| io_error(error.to_string()))?
                    .to_str()
                    .ok_or_else(|| io_error("orphan allocation is not UTF-8"))?
                    .to_owned();
                journal::allocation_path(&self.root, &allocation)?;
                self.journal.lock().append(JournalEvent::OrphanCustody {
                    allocation,
                    requested_bytes: bytes,
                })?;
                state.orphan_custody.insert(directory, bytes);
            }
        }

        let unpublished = state
            .entries
            .iter()
            .filter_map(|(key, entry)| {
                (!entry.started
                    && matches!(entry.current(), CommandResourceStatus::Admitted { .. }))
                .then(|| {
                    entry
                        .directory()
                        .map(|directory| (key.clone(), directory.clone()))
                })
                .flatten()
            })
            .collect::<Vec<_>>();
        for (key, directory) in unpublished {
            match std::fs::remove_dir(&directory) {
                Ok(()) => {
                    let disposition = TerminalDisposition::CancelledBeforeStart;
                    self.journal.lock().append(JournalEvent::Terminal {
                        producer: key.producer.clone(),
                        actor: key.producer.clone(),
                        command: key.command.clone(),
                        disposition,
                    })?;
                    if state.entries.contains_key(&key) {
                        state.update_entry(&key, |entry| {
                            entry.allocation = None;
                            entry.status.send_replace(disposition.into());
                        });
                    }
                    state.release_active(&key);
                }
                Err(error) => {
                    state.set_status(
                        &key,
                        CommandResourceStatus::CleanupUnconfirmed {
                            detail: format!("cannot fence unpublished allocation: {error}"),
                        },
                    );
                }
            }
        }
        // An admission row without an allocation row is the crash window
        // before a launch grant became externally visible. Requeueing it
        // would turn recovery into a second submission, so retain the
        // identity and settle it before accepting new work.
        let unfinished = state
            .entries
            .iter()
            .filter(|(_, entry)| entry.allocation.is_none() && entry.current().is_queued())
            .map(|(key, _)| key.clone())
            .collect::<Vec<_>>();
        for key in unfinished {
            let disposition = TerminalDisposition::CancelledBeforeStart;
            self.journal.lock().append(JournalEvent::Terminal {
                producer: key.producer.clone(),
                actor: key.producer.clone(),
                command: key.command.clone(),
                disposition,
            })?;
            state.set_status(&key, disposition.into());
            state.release_active(&key);
        }
        self.cleanup_unissued(&mut state);
        self.admit_waiters(&mut state);
        Ok(())
    }

    pub fn policy(&self) -> &CommandResourcePolicy {
        &self.policy
    }

    pub fn observation(&self) -> CommandResourceObservation {
        self.observe();
        let state = self.state.lock();
        let mut observation = CommandResourceObservation {
            active: state.active.len(),
            historical: state.entries.len().saturating_sub(state.active.len()),
            retained_allocations: state.retained_allocations.len() + state.orphan_custody.len(),
            cleanup_failures: state.cleanup_failures.len() + state.orphan_custody.len(),
            sealed_producers: state.sealed_producers.len(),
            ..CommandResourceObservation::default()
        };
        observation.process_count = bounded_process_count(&self.root, 4096).ok();
        observation.memory_bytes = read_scalar(&self.root.join("memory.current")).ok();
        observation.memory_pressure_avg10_micros =
            read_pressure_avg10(&self.root.join("memory.pressure")).ok();
        observation.cpu_usage_micros = read_counter(&self.root.join("cpu.stat"), "usage_usec").ok();
        if let Ok((read, write)) = read_io_bytes(&self.root.join("io.stat")) {
            observation.io_read_bytes = Some(read);
            observation.io_write_bytes = Some(write);
        }
        observation
    }

    fn check_run(state: &State, identity: &CommandRunIdentity) -> std::io::Result<()> {
        identity.validate()?;
        if state.run_epochs.get(&identity.run) != Some(&identity.host_epoch) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "resource host epoch is not current",
            ));
        }
        if state.producers.values().any(|record| {
            record.identity.run.run == identity.run
                && record.identity.run.host_epoch < identity.host_epoch
                && record.state == ProducerState::Retiring
        }) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::WouldBlock,
                "predecessor resource cleanup is not confirmed",
            ));
        }
        Ok(())
    }

    fn check_producer(state: &State, key: &str) -> std::io::Result<()> {
        if let Some(record) = state.producers.get(key) {
            Self::check_run(state, &record.identity.run)?;
            if record.state != ProducerState::Open {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "resource producer is retired",
                ));
            }
        } else {
            // Direct mechanism fixtures predate typed run admission. Production
            // callers can reach this function only through a registered producer.
            #[cfg(not(test))]
            return Err(io_error(
                "resource producer was not registered by its run owner",
            ));
            #[cfg(test)]
            if !state.run_epochs.is_empty() {
                return Err(io_error(
                    "resource producer was not registered by its run owner",
                ));
            }
        }
        Ok(())
    }

    fn check_issuance(&self, state: &State, key: &str) -> std::io::Result<()> {
        self.journal.lock().ensure_certain()?;
        Self::check_producer(state, key)
    }

    /// Advance the run fence before any cancellation. Retrying with the same
    /// still-held host lease resumes cleanup without reopening producers.
    fn admit_run(&self, identity: &CommandRunIdentity) -> std::io::Result<()> {
        identity.validate()?;
        {
            let mut state = self.state.lock();
            match state.run_epochs.get(&identity.run) {
                Some(epoch) if *epoch > identity.host_epoch => {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::PermissionDenied,
                        "stale resource host epoch",
                    ))
                }
                Some(epoch) if *epoch == identity.host_epoch => {}
                _ => {
                    self.journal.lock().append(JournalEvent::EpochFence {
                        identity: identity.clone(),
                    })?;
                    state
                        .run_epochs
                        .insert(identity.run.clone(), identity.host_epoch);
                    for record in state.producers.values_mut() {
                        if record.identity.run.run == identity.run
                            && record.identity.run.host_epoch < identity.host_epoch
                            && record.state == ProducerState::Open
                        {
                            record.state = ProducerState::Retiring;
                        }
                    }
                }
            }
        }
        let (producers, commands) = {
            let state = self.state.lock();
            let producers = state
                .producers
                .iter()
                .filter(|(_, record)| {
                    record.identity.run.run == identity.run
                        && record.identity.run.host_epoch < identity.host_epoch
                        && record.state == ProducerState::Retiring
                })
                .map(|(key, _)| key.clone())
                .collect::<HashSet<_>>();
            let commands = state
                .entries
                .keys()
                .filter(|key| producers.contains(&key.producer))
                .cloned()
                .collect::<Vec<_>>();
            (producers, commands)
        };
        for key in commands {
            self.cancel(&key.producer, &key.command)?;
        }
        self.observe();
        for producer in producers {
            self.seal_producer(&producer)?;
        }
        let state = self.state.lock();
        self.journal.lock().ensure_certain()?;
        Self::check_run(&state, identity)
    }

    fn producer_key(
        &self,
        identity: &CommandProducerIdentity,
        issuance: bool,
    ) -> std::io::Result<String> {
        identity.run.validate()?;
        let key = identity.key();
        if !valid_key(&key) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "invalid resource producer identity",
            ));
        }
        if issuance {
            let mut state = self.state.lock();
            self.journal.lock().ensure_certain()?;
            Self::check_run(&state, &identity.run)?;
            if state.sealed_producers.contains(&key) {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "resource producer is sealed",
                ));
            }
            if let Some(record) = state.producers.get(&key) {
                if record.identity != *identity || record.state != ProducerState::Open {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::PermissionDenied,
                        "resource producer is retired",
                    ));
                }
            } else {
                self.journal.lock().append(JournalEvent::ProducerOpened {
                    identity: identity.clone(),
                })?;
                state.producers.insert(
                    key.clone(),
                    ProducerRecord {
                        identity: identity.clone(),
                        state: ProducerState::Open,
                    },
                );
            }
        }
        Ok(key)
    }

    fn producer_directory(&self, identity: &CommandProducerIdentity) -> std::io::Result<PathBuf> {
        let key = self.producer_key(identity, true)?;
        let state = self.state.lock();
        self.check_issuance(&state, &key)?;
        self.actor_directory(&key)
    }

    fn actor_directory(&self, actor: &str) -> std::io::Result<PathBuf> {
        if !valid_key(actor) {
            return Err(io_error("invalid actor resource identity"));
        }
        let dir = self.root.join(actor);
        match std::fs::create_dir(&dir) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
        std::fs::write(dir.join("cgroup.subtree_control"), "+memory")?;
        Ok(dir)
    }

    /// Acceptance is retained independently of every observing transport future.
    fn submit(&self, actor: &str, id: &str, bytes: u64) -> std::io::Result<CommandResourceStatus> {
        self.submit_inner(actor, id, Some(bytes))
    }

    /// Native launches may claim a hosted job's existing grant. New identities
    /// always receive the small-command limit; native input cannot choose it.
    fn submit_native(&self, actor: &str, id: &str) -> std::io::Result<CommandResourceStatus> {
        self.submit_inner(actor, id, None)
    }

    fn submit_inner(
        &self,
        actor: &str,
        id: &str,
        requested: Option<u64>,
    ) -> std::io::Result<CommandResourceStatus> {
        let key = validate_key(actor, id)?;
        let bytes = requested.unwrap_or(NATIVE_COMMAND_BYTES);
        if bytes == 0 || bytes > self.policy.general_bytes {
            return Err(io_error("command memory must fit the general allowance"));
        }
        let mut state = self.state.lock();
        self.check_issuance(&state, actor)?;
        if state.sealed_producers.contains(actor) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "resource producer is sealed",
            ));
        }
        if let Some(entry) = state.entries.get(&key) {
            if requested.is_some() && entry.bytes.is_some_and(|previous| previous != bytes) {
                return Err(io_error(
                    "command identity already accepted with different memory",
                ));
            }
            return Ok(entry.current());
        }
        self.journal.lock().append(JournalEvent::Admission {
            producer: actor.to_owned(),
            actor: actor.to_owned(),
            command: id.to_owned(),
            requested_bytes: bytes,
        })?;
        state.insert_entry(
            key.clone(),
            Entry::new(CommandResourceStatus::Queued, Some(bytes)),
            true,
        );
        state.queue.push(CommandRequest {
            key: key.clone(),
            requested_bytes: bytes,
        });
        self.admit_waiters(&mut state);
        Ok(state.entries[&key].current())
    }

    /// Permanently fence new command identities from a retired producer.
    fn seal_producer(&self, producer: &str) -> std::io::Result<()> {
        if !valid_key(producer) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "invalid resource producer identity",
            ));
        }
        let mut state = self.state.lock();
        if state.sealed_producers.contains(producer) {
            return Ok(());
        }
        if state
            .producers
            .get(producer)
            .is_some_and(|record| record.state == ProducerState::Open)
        {
            self.journal.lock().append(JournalEvent::ProducerRetiring {
                producer: producer.to_owned(),
            })?;
            state.producers.get_mut(producer).unwrap().state = ProducerState::Retiring;
        }
        if state.active.iter().any(|key| key.producer == producer) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::WouldBlock,
                "cannot seal a producer with active commands",
            ));
        }
        if state
            .entries
            .iter()
            .any(|(key, entry)| key.producer == producer && entry.allocation.is_some())
        {
            return Err(std::io::Error::new(
                std::io::ErrorKind::WouldBlock,
                "cannot seal a producer with retained allocations",
            ));
        }
        self.journal.lock().append(JournalEvent::ProducerSealed {
            producer: producer.to_owned(),
        })?;
        if let Some(record) = state.producers.get_mut(producer) {
            record.state = ProducerState::Sealed;
        }
        state.sealed_producers.insert(producer.to_owned());
        let retired = state
            .entries
            .iter()
            .filter_map(|(key, entry)| {
                (key.producer == producer
                    && !state.active.contains(key)
                    && entry.allocation.is_none())
                .then_some(key.clone())
            })
            .collect::<Vec<_>>();
        for key in retired {
            state.acknowledge(&key);
        }
        Ok(())
    }

    /// Acknowledge that the producer no longer needs a terminal result's detail.
    /// The identity tombstone remains, so a delayed submission cannot revive it.
    fn acknowledge(&self, actor: &str, id: &str) -> std::io::Result<()> {
        let key = validate_key(actor, id)?;
        let mut state = self.state.lock();
        if !state.entries.contains_key(&key) {
            return Err(io_error("unknown command"));
        }
        if state.active.contains(&key) {
            return Err(io_error("cannot acknowledge an active command"));
        }
        if state.entries[&key].allocation.is_some() {
            return Err(io_error(
                "cannot acknowledge a command with a retained allocation",
            ));
        }
        if state.acknowledged.contains(&key) {
            return Ok(());
        }
        self.journal.lock().append(JournalEvent::Acknowledged {
            producer: actor.to_owned(),
            actor: actor.to_owned(),
            command: id.to_owned(),
        })?;
        state.acknowledge(&key);
        Ok(())
    }

    async fn wait(&self, actor: &str, id: &str) -> std::io::Result<CommandResourceStatus> {
        let mut changes = self
            .state
            .lock()
            .entries
            .get(&validate_key(actor, id)?)
            .ok_or_else(|| io_error("unknown command"))?
            .status
            .subscribe();
        loop {
            let status = changes.borrow_and_update().clone();
            if !status.is_queued() {
                if matches!(status, CommandResourceStatus::Admitted { .. }) {
                    self.check_issuance(&self.state.lock(), actor)?;
                }
                return Ok(status);
            }
            changes
                .changed()
                .await
                .map_err(|_| io_error("resource owner stopped"))?;
        }
    }

    fn admit_waiters(&self, state: &mut State) {
        state.queue.retain_external_custody(
            state
                .orphan_custody
                .values()
                .fold(0u64, |sum, bytes| sum.saturating_add(*bytes)),
        );
        while let Some(CommandRequest {
            key,
            requested_bytes: bytes,
        }) = state.queue.next()
        {
            if self.check_issuance(state, &key.producer).is_err() {
                // Retired work remains in owner custody until retirement publishes its terminal event.
                continue;
            }
            let configured = self.configure_command(&key, bytes);
            match configured {
                Ok(directory) => {
                    let allocation = format!("{}/{}", key.producer, key.command);
                    if let Err(error) = self.journal.lock().append(JournalEvent::Allocation {
                        producer: key.producer.clone(),
                        actor: key.producer.clone(),
                        command: key.command.clone(),
                        requested_bytes: bytes,
                        allocation,
                    }) {
                        match self.remove_allocation_directory(&directory) {
                            Ok(()) => {
                                state.release_active(&key);
                                state.set_status(
                                    &key,
                                    CommandResourceStatus::CleanupUnconfirmed {
                                        detail: format!("allocation publication failed: {error}"),
                                    },
                                );
                            }
                            Err(cleanup) => state.retain_unissued(
                                &key,
                                directory,
                                format!(
                                "allocation publication failed: {error}; cleanup failed: {cleanup}"
                            ),
                            ),
                        }
                        continue;
                    }
                    state.update_entry(&key, |entry| {
                        entry.allocation = Some(AllocationCustody::Issued(directory.clone()));
                        entry
                            .status
                            .send_replace(CommandResourceStatus::Admitted { cgroup: directory });
                    });
                }
                Err(SetupFailure::Unallocated(error)) => {
                    state.release_active(&key);
                    let terminal = self.journal.lock().append(JournalEvent::Terminal {
                        producer: key.producer.clone(),
                        actor: key.producer.clone(),
                        command: key.command.clone(),
                        disposition: TerminalDisposition::CancelledBeforeStart,
                    });
                    state.set_status(
                        &key,
                        CommandResourceStatus::CleanupUnconfirmed {
                            detail: match terminal {
                                Ok(()) => error.to_string(),
                                Err(publication) => format!(
                                    "allocation setup failed: {error}; terminal publication failed: {publication}"
                                ),
                            },
                        },
                    );
                }
                Err(SetupFailure::Retained {
                    directory,
                    setup,
                    cleanup,
                }) => {
                    state.retain_unissued(
                        &key,
                        directory,
                        format!("allocation setup failed: {setup}; cleanup failed: {cleanup}"),
                    );
                }
            }
        }
    }

    fn cleanup_unissued(&self, state: &mut State) {
        let pending = state
            .retained_allocations
            .iter()
            .filter_map(|key| match &state.entries[key].allocation {
                Some(AllocationCustody::Unissued { directory, failure }) => {
                    Some((key.clone(), directory.clone(), failure.clone()))
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        for (key, directory, failure) in pending {
            let removed = match self.remove_allocation_directory(&directory) {
                Ok(()) => Ok(()),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Err(error) => Err(error),
            };
            let result = removed.and_then(|()| {
                self.journal.lock().append(JournalEvent::Terminal {
                    producer: key.producer.clone(),
                    actor: key.producer.clone(),
                    command: key.command.clone(),
                    disposition: TerminalDisposition::CancelledBeforeStart,
                })
            });
            match result {
                Ok(()) => state.update_entry(&key, |entry| {
                    entry.allocation = None;
                    entry
                        .status
                        .send_replace(CommandResourceStatus::CancelledBeforeStart);
                }),
                Err(error) => state.set_status(
                    &key,
                    CommandResourceStatus::CleanupUnconfirmed {
                        detail: format!("{failure}; cleanup retry unconfirmed: {error}"),
                    },
                ),
            }
        }
    }

    fn remove_allocation_directory(&self, directory: &Path) -> std::io::Result<()> {
        #[cfg(test)]
        if self
            .fail_next_allocation_cleanup
            .swap(false, std::sync::atomic::Ordering::Relaxed)
        {
            return Err(io_error("injected allocation cleanup failure"));
        }
        std::fs::remove_dir(directory)
    }

    fn configure_command(&self, key: &CommandKey, bytes: u64) -> Result<PathBuf, SetupFailure> {
        let dir = self.actor_directory(&key.producer)?.join(&key.command);
        std::fs::create_dir(&dir)?;
        #[cfg(test)]
        if let Some(control) = self.fail_next_control_write.lock().take() {
            // A directory at a control path gives deterministic write and
            // removal failures on a temporary filesystem, without cgroup access.
            std::fs::create_dir(dir.join(control))?;
        }
        let result = (|| {
            std::fs::write(dir.join("memory.max"), bytes.to_string())?;
            std::fs::write(
                dir.join("memory.swap.max"),
                self.policy.swap_max_bytes.to_string(),
            )?;
            std::fs::write(dir.join("memory.oom.group"), "1")
        })();
        if let Err(error) = result {
            return Err(match self.remove_allocation_directory(&dir) {
                Ok(()) => SetupFailure::Unallocated(error),
                Err(cleanup) => SetupFailure::Retained {
                    directory: dir,
                    setup: error,
                    cleanup,
                },
            });
        }
        Ok(dir)
    }

    fn started(&self, actor: &str, id: &str) -> std::io::Result<CommandResourceStatus> {
        let key = validate_key(actor, id)?;
        let mut state = self.state.lock();
        self.check_issuance(&state, actor)?;
        let entry = state
            .entries
            .get(&key)
            .ok_or_else(|| io_error("unknown command"))?;
        if matches!(entry.current(), CommandResourceStatus::Admitted { .. }) {
            self.journal.lock().append(JournalEvent::Started {
                producer: actor.to_owned(),
                actor: actor.to_owned(),
                command: id.to_owned(),
            })?;
            state.update_entry(&key, |entry| {
                entry.started = true;
                entry.status.send_replace(CommandResourceStatus::Running);
            });
        }
        Ok(state.entries[&key].current())
    }

    fn status(&self, actor: &str, id: &str) -> std::io::Result<CommandResourceStatus> {
        self.observe();
        self.state
            .lock()
            .entries
            .get(&validate_key(actor, id)?)
            .map(Entry::current)
            .ok_or_else(|| io_error("unknown command"))
    }

    fn cancel(&self, actor: &str, id: &str) -> std::io::Result<CommandResourceStatus> {
        let key = validate_key(actor, id)?;
        let mut state = self.state.lock();
        // A tombstone prevents a delayed submission after cancellation from starting.
        if !state.entries.contains_key(&key) {
            self.journal
                .lock()
                .append(JournalEvent::CancellationFence {
                    producer: actor.to_owned(),
                    actor: actor.to_owned(),
                    command: id.to_owned(),
                })?;
            state.insert_entry(
                key,
                Entry::new(CommandResourceStatus::CancelledBeforeStart, None),
                false,
            );
            return Ok(CommandResourceStatus::CancelledBeforeStart);
        }
        if !state.entries[&key].cancellation_requested
            && (state.active.contains(&key) || state.entries[&key].allocation.is_some())
        {
            self.journal
                .lock()
                .append(JournalEvent::CancellationRequested {
                    producer: actor.to_owned(),
                    actor: actor.to_owned(),
                    command: id.to_owned(),
                })?;
            state.update_entry(&key, |entry| entry.cancellation_requested = true);
        }
        if matches!(
            state.entries[&key].allocation,
            Some(AllocationCustody::Unissued { .. })
        ) {
            self.cleanup_unissued(&mut state);
            return Ok(state.entries[&key].current());
        }
        let (mut released, directory, started) = {
            let entry = &state.entries[&key];
            (
                entry.current().is_queued(),
                entry.directory().cloned(),
                entry.started,
            )
        };
        let mut directory_removed = false;
        let mut resource_exhausted = matches!(
            state.entries[&key].current(),
            CommandResourceStatus::DrainingAfterOom
                | CommandResourceStatus::ResourceExhausted { .. }
        );
        if let Some(directory) = directory {
            let cleanup = (|| -> std::io::Result<bool> {
                match std::fs::symlink_metadata(&directory) {
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(true),
                    Err(error) => return Err(error),
                    Ok(metadata) if !metadata.is_dir() || metadata.file_type().is_symlink() => {
                        return Err(io_error("recorded allocation is not a directory"));
                    }
                    Ok(_) => {}
                }
                if read_counter(&directory.join("cgroup.events"), "populated")? == 0 {
                    resource_exhausted |=
                        read_counter(&directory.join("memory.events"), "oom_kill")? > 0;
                    match std::fs::remove_dir(&directory) {
                        Ok(()) => return Ok(true),
                        Err(error) if error.raw_os_error() == Some(libc::EBUSY) => {}
                        Err(error) => return Err(error),
                    }
                }
                std::fs::write(directory.join("cgroup.kill"), "1")?;
                Ok(false)
            })();
            directory_removed = match cleanup {
                Ok(removed) => removed,
                Err(error) => match std::fs::symlink_metadata(&directory) {
                    Err(missing) if missing.kind() == std::io::ErrorKind::NotFound => true,
                    _ => return Err(error),
                },
            };
            released |= directory_removed;
        }
        if released {
            let disposition = if resource_exhausted {
                TerminalDisposition::ResourceExhausted {}
            } else if started {
                TerminalDisposition::Cancelled
            } else {
                TerminalDisposition::CancelledBeforeStart
            };
            self.journal.lock().append(JournalEvent::Terminal {
                producer: actor.to_owned(),
                actor: actor.to_owned(),
                command: id.to_owned(),
                disposition,
            })?;
            state.update_entry(&key, |entry| {
                if directory_removed {
                    entry.allocation = None;
                }
                entry.status.send_replace(disposition.into());
            });
            state.release_active(&key);
            self.admit_waiters(&mut state);
        }
        Ok(state.entries[&key].current())
    }

    #[cfg(test)]
    fn has_unknown_orphan_custody(&self) -> bool {
        self.observe();
        !self.state.lock().orphan_custody.is_empty()
    }

    fn cleanup_orphans(&self, state: &mut State) {
        let directories = state.orphan_custody.keys().cloned().collect::<Vec<_>>();
        for directory in directories {
            let result = (|| -> std::io::Result<bool> {
                match std::fs::symlink_metadata(&directory) {
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(error) => return Err(error),
                    Ok(metadata) if !metadata.is_dir() || metadata.file_type().is_symlink() => {
                        return Err(io_error("orphan allocation is not a directory"));
                    }
                    Ok(_) => {
                        if read_counter(&directory.join("cgroup.events"), "populated")? > 0 {
                            std::fs::write(directory.join("cgroup.kill"), "1")?;
                            return Ok(false);
                        }
                        std::fs::remove_dir(&directory)?;
                    }
                }
                let allocation = directory
                    .strip_prefix(&self.root)
                    .map_err(|error| io_error(error.to_string()))?
                    .to_str()
                    .ok_or_else(|| io_error("orphan allocation is not UTF-8"))?
                    .to_owned();
                self.journal
                    .lock()
                    .append(JournalEvent::OrphanReleased { allocation })?;
                Ok(true)
            })();
            match result {
                Ok(true) => {
                    state.orphan_custody.remove(&directory);
                }
                Ok(false) => {}
                Err(error) => {
                    tracing::warn!(path = %directory.display(), %error, "orphan cleanup remains unconfirmed")
                }
            }
        }
    }

    fn observe(&self) {
        let mut state = self.state.lock();
        self.cleanup_orphans(&mut state);
        self.cleanup_unissued(&mut state);
        let mut released = Vec::new();
        let active = state.active.iter().cloned().collect::<Vec<_>>();
        for key in &active {
            let Some(entry) = state.entries.get(key) else {
                tracing::error!(actor = %key.producer, command = %key.command,
                    "active command has no retained ownership entry");
                continue;
            };
            if matches!(
                entry.current(),
                CommandResourceStatus::CleanupUnconfirmed { .. }
            ) && !entry.cancellation_requested
            {
                continue;
            }
            let Some(dir) = entry.directory().cloned() else {
                continue;
            };
            let started = entry.started;
            let cancellation_requested = entry.cancellation_requested;
            let result = (|| -> std::io::Result<bool> {
                let populated = read_counter(&dir.join("cgroup.events"), "populated")?;
                let oom = read_counter(&dir.join("memory.events"), "oom_kill")?;
                if populated > 0 {
                    // A group kill can precede reaping. Report it immediately
                    // without issuing terminal evidence while descendants remain.
                    state.update_entry(key, |entry| {
                        entry.started = true;
                        if oom > 0
                            && *entry.status.borrow() != CommandResourceStatus::DrainingAfterOom
                        {
                            entry
                                .status
                                .send_replace(CommandResourceStatus::DrainingAfterOom);
                        }
                    });
                    return Ok(false);
                }
                if !started && !cancellation_requested {
                    return Ok(false);
                }
                // Removal invalidates retained join descriptors, fencing a late spawn.
                std::fs::remove_dir(dir)?;
                let disposition = if oom > 0 {
                    TerminalDisposition::ResourceExhausted {}
                } else if cancellation_requested {
                    TerminalDisposition::Cancelled
                } else {
                    TerminalDisposition::Completed
                };
                self.journal.lock().append(JournalEvent::Terminal {
                    producer: key.producer.clone(),
                    actor: key.producer.clone(),
                    command: key.command.clone(),
                    disposition,
                })?;
                state.set_status(key, disposition.into());
                Ok(true)
            })();
            match result {
                Ok(true) => {
                    state.update_entry(key, |entry| entry.allocation = None);
                    released.push(key.clone());
                }
                Ok(false) => {}
                Err(error) => {
                    state.set_status(
                        key,
                        CommandResourceStatus::CleanupUnconfirmed {
                            detail: error.to_string(),
                        },
                    );
                }
            }
        }
        for key in released {
            state.release_active(&key);
        }
        self.admit_waiters(&mut state);
    }

    async fn admit_actor_for(
        self: &Arc<Self>,
        run: &CommandRunIdentity,
    ) -> std::io::Result<ActorStartReservation> {
        self.admit_actor_inner(Some(run)).await
    }

    async fn admit_actor_inner(
        self: &Arc<Self>,
        run: Option<&CommandRunIdentity>,
    ) -> std::io::Result<ActorStartReservation> {
        let start = tokio::time::Instant::now();
        let deadline = start + Duration::from_secs(self.policy.actor_start_timeout_seconds);
        let mut logged_waiting = false;
        let mut last_warn = start;
        loop {
            if let Some(run) = run {
                Self::check_run(&self.state.lock(), run)?;
            }
            let available = read_counter(Path::new("/proc/meminfo"), "MemAvailable:")? * 1024;
            let slice_available = actor_slice_available(&self.actor_slice)?;
            let decision = {
                let state = self.state.lock();
                if let Some(run) = run {
                    self.journal.lock().ensure_certain()?;
                    Self::check_run(&state, run)?;
                }
                let mut pending = self.actor_starts.lock();
                let decision = actor_start_decision(&self.policy, available, *pending)
                    .map_err(|shortfall| format!("host: {shortfall}"))
                    .and_then(|()| {
                        (slice_available.remaining.saturating_sub(*pending)
                            >= self.policy.actor_start_bytes)
                            .then_some(())
                            .ok_or_else(|| {
                                format!(
                                    "actor memory limit {}/{}: current={} limit={} remaining={} bytes; pending actor starts={} bytes; new start={} bytes needed",
                                    slice_available.group.display(),
                                    slice_available.kind.file_name(),
                                    slice_available.current,
                                    slice_available.limit,
                                    slice_available.remaining,
                                    *pending,
                                    self.policy.actor_start_bytes
                                )
                            })
                    });
                if decision.is_ok() {
                    *pending += self.policy.actor_start_bytes;
                }
                decision
            };
            match decision {
                Ok(()) => {
                    return Ok(ActorStartReservation {
                        owner: self.clone(),
                    });
                }
                Err(shortfall) => {
                    let now = tokio::time::Instant::now();
                    if !logged_waiting {
                        tracing::info!(%shortfall, "actor admission waiting");
                        logged_waiting = true;
                        last_warn = now;
                    } else if now.saturating_duration_since(last_warn) >= Duration::from_secs(30) {
                        tracing::warn!(
                            %shortfall,
                            elapsed_secs = now.saturating_duration_since(start).as_secs(),
                            "actor admission still waiting"
                        );
                        last_warn = now;
                    }
                    if now >= deadline {
                        let hint = competing_daemon_hint()
                            .map(|hint| format!(" ({hint})"))
                            .unwrap_or_default();
                        return Err(io_error(format!(
                            "actor resource admission timed out after {}s; actor not started: {shortfall}{hint}",
                            start.elapsed().as_secs(),
                        )));
                    }
                }
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    }
}
pub struct ActorStartReservation {
    owner: Arc<CommandResources>,
}
impl Drop for ActorStartReservation {
    fn drop(&mut self) {
        *self.owner.actor_starts.lock() -= self.owner.policy.actor_start_bytes;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) fn owner(root: &Path) -> CommandResources {
        let policy = policy();
        CommandResources {
            root: root.to_path_buf(),
            actor_slice: root.to_path_buf(),
            state: Mutex::new(State {
                entries: HashMap::new(),
                orphan_custody: HashMap::new(),
                active: HashSet::new(),
                cleanup_failures: HashSet::new(),
                retained_allocations: HashSet::new(),
                queue: Queue::new(
                    policy.general_bytes,
                    policy.protected_bytes,
                    NATIVE_COMMAND_BYTES,
                ),
                sealed_producers: HashSet::new(),
                run_epochs: HashMap::new(),
                producers: HashMap::new(),
                acknowledged: HashSet::new(),
            }),
            journal: Mutex::new(Journal::ephemeral()),
            policy,
            actor_starts: Mutex::new(0),
            fail_next_allocation_cleanup: std::sync::atomic::AtomicBool::new(false),
            fail_next_control_write: Mutex::new(None),
        }
    }

    pub(super) fn owner_with_journal(root: &Path, journal_path: PathBuf) -> CommandResources {
        try_owner_with_journal(root, journal_path).unwrap()
    }

    pub(super) fn try_owner_with_journal(
        root: &Path,
        journal_path: PathBuf,
    ) -> std::io::Result<CommandResources> {
        std::fs::create_dir_all(root)?;
        let policy = policy();
        let anchor = DirectoryAnchor::open_existing(
            journal_path.parent().expect("test journal has a parent"),
        )?;
        let (journal, events) = Journal::open(
            &anchor,
            journal_path.file_name().expect("test journal has a name"),
        )?;
        let owner = CommandResources {
            root: root.to_path_buf(),
            actor_slice: root.to_path_buf(),
            state: Mutex::new(State {
                entries: HashMap::new(),
                orphan_custody: HashMap::new(),
                active: HashSet::new(),
                cleanup_failures: HashSet::new(),
                retained_allocations: HashSet::new(),
                queue: Queue::new(
                    policy.general_bytes,
                    policy.protected_bytes,
                    NATIVE_COMMAND_BYTES,
                ),
                sealed_producers: HashSet::new(),
                run_epochs: HashMap::new(),
                producers: HashMap::new(),
                acknowledged: HashSet::new(),
            }),
            journal: Mutex::new(journal),
            policy,
            actor_starts: Mutex::new(0),
            fail_next_allocation_cleanup: std::sync::atomic::AtomicBool::new(false),
            fail_next_control_write: Mutex::new(None),
        };
        owner.reconcile(events)?;
        Ok(owner)
    }

    fn policy() -> CommandResourcePolicy {
        CommandResourcePolicy {
            machine_headroom_bytes: 6 * GIB,
            actor_start_bytes: GIB,
            ..CommandResourcePolicy::default()
        }
    }

    /// Writes a synthetic `<proc_root>/<pid>/{cmdline,status}` pair with the
    /// same shape the real `/proc` exposes: NUL-joined argv and a `VmRSS:`
    /// line in kB.
    fn fake_process(proc_root: &Path, pid: u32, cmdline: &[&str], rss_kib: u64) {
        let dir = proc_root.join(pid.to_string());
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("cmdline"), cmdline.join("\0") + "\0").unwrap();
        std::fs::write(dir.join("status"), format!("VmRSS:\t  {rss_kib} kB\n")).unwrap();
    }

    #[test]
    fn competing_daemon_hint_names_matching_processes_by_command_line() {
        // An admission timeout should not just report a shortfall in the
        // abstract — it should say what is plausibly holding the memory,
        // when that is cheaply knowable from `/proc`.
        let root = tempfile::tempdir().unwrap();
        fake_process(
            root.path(),
            4242,
            &["/nix/store/x/bin/tidepool-extract-worker", "--daemon"],
            2 * 1024 * 1024,
        );
        fake_process(
            root.path(),
            4343,
            &["/nix/store/x/bin/tidepool-extract", "--persistent"],
            512 * 1024,
        );
        fake_process(
            root.path(),
            4444,
            &["/usr/bin/unrelated-thing"],
            8 * 1024 * 1024,
        );

        let hint = competing_daemon_hint_under(root.path())
            .expect("matching processes in the synthetic proc root must be found");
        assert!(
            hint.contains("tidepool-extract-worker (pid 4242) 2.0 GiB"),
            "hint: {hint}"
        );
        assert!(
            hint.contains("tidepool-extract (pid 4343) 0.5 GiB"),
            "hint: {hint}"
        );
        assert!(!hint.contains("unrelated-thing"), "hint: {hint}");
        assert!(
            hint.starts_with("2.5 GiB held by compile daemons:"),
            "hint: {hint}"
        );
    }

    #[test]
    fn competing_daemon_hint_is_none_when_nothing_matches() {
        let root = tempfile::tempdir().unwrap();
        fake_process(root.path(), 5555, &["/usr/bin/unrelated-thing"], 1024);
        assert_eq!(competing_daemon_hint_under(root.path()), None);
    }

    #[test]
    fn admits_when_available_minus_pending_covers_headroom_and_start() {
        let policy = policy();
        // Exactly headroom + start, no pending.
        assert_eq!(actor_start_decision(&policy, 7 * GIB, 0), Ok(()));
        // Comfortably over, with some pending already deducted.
        assert_eq!(actor_start_decision(&policy, 10 * GIB, 2 * GIB), Ok(()));
    }

    #[test]
    fn refuses_with_shortfall_numbers() {
        let policy = policy();
        let err = actor_start_decision(&policy, 3 * GIB + 200 * MIB, GIB).unwrap_err();
        assert_eq!(
            err,
            AdmissionShortfall {
                available: 3 * GIB + 200 * MIB,
                pending: GIB,
                headroom: 6 * GIB,
                start: GIB,
            }
        );
        assert_eq!(
            err.to_string(),
            "2.2 GiB available after 1.0 GiB pending actor starts; \
             7.0 GiB needed (6.0 GiB headroom + 1.0 GiB start)"
        );
    }

    #[test]
    fn pending_counts_against_availability() {
        let policy = policy();
        // Plenty raw available, but pending starts already claim it all.
        assert!(actor_start_decision(&policy, 8 * GIB, 8 * GIB).is_err());
        // One byte more pending than headroom+start allows tips it over.
        assert_eq!(actor_start_decision(&policy, 14 * GIB, 7 * GIB), Ok(()));
        assert!(actor_start_decision(&policy, 14 * GIB, 7 * GIB + 1).is_err());
    }

    #[test]
    fn replay_rejects_command_identity_reuse_with_a_changed_budget() {
        let root = tempfile::tempdir().unwrap();
        let owner = owner(root.path());
        let events = vec![
            JournalEvent::Admission {
                producer: "actor-1".into(),
                actor: "actor-1".into(),
                command: "command-1".into(),
                requested_bytes: MIB,
            },
            JournalEvent::Admission {
                producer: "actor-1".into(),
                actor: "actor-1".into(),
                command: "command-1".into(),
                requested_bytes: 2 * MIB,
            },
        ];
        assert!(owner.reconcile(events).is_err());
    }

    #[test]
    fn acknowledgment_compacts_detail_and_sealing_fences_late_submissions() {
        let root = tempfile::tempdir().unwrap();
        let owner = owner(root.path());
        let key = validate_key("actor-1", "command-1").unwrap();
        owner.state.lock().insert_entry(
            key,
            Entry::new(CommandResourceStatus::Completed, Some(MIB)),
            false,
        );

        owner.acknowledge("actor-1", "command-1").unwrap();
        assert_eq!(
            owner.status("actor-1", "command-1").unwrap(),
            CommandResourceStatus::Retired
        );
        owner.seal_producer("actor-1").unwrap();
        assert!(owner.submit("actor-1", "late-command", MIB).is_err());
    }

    #[test]
    fn cancellation_before_submission_is_a_durable_identity_fence() {
        let root = tempfile::tempdir().unwrap();
        let owner = owner(root.path());
        owner
            .reconcile(vec![JournalEvent::CancellationFence {
                producer: "actor-1".into(),
                actor: "actor-1".into(),
                command: "command-1".into(),
            }])
            .unwrap();
        assert_eq!(
            owner.submit("actor-1", "command-1", MIB).unwrap(),
            CommandResourceStatus::CancelledBeforeStart
        );
    }

    #[test]
    fn recovery_fences_an_admission_without_relaunching_it() {
        let root = tempfile::tempdir().unwrap();
        let owner = owner(root.path());
        owner
            .reconcile(vec![JournalEvent::Admission {
                producer: "actor-1".into(),
                actor: "actor-1".into(),
                command: "command-1".into(),
                requested_bytes: MIB,
            }])
            .unwrap();

        assert_eq!(
            owner.status("actor-1", "command-1").unwrap(),
            CommandResourceStatus::CancelledBeforeStart
        );
        assert_eq!(owner.observation().active, 0);
        assert!(!root.path().join("actor-1/command-1").exists());
        assert_eq!(
            owner.submit("actor-1", "command-1", MIB).unwrap(),
            CommandResourceStatus::CancelledBeforeStart
        );
    }

    fn fake_allocation(root: &Path, actor: &str, command: &str, populated: u64) {
        fake_allocation_with_oom(root, actor, command, populated, 0);
    }

    fn fake_allocation_with_oom(
        root: &Path,
        actor: &str,
        command: &str,
        populated: u64,
        oom_kill: u64,
    ) {
        let directory = root.join(actor).join(command);
        std::fs::create_dir_all(&directory).unwrap();
        std::fs::write(directory.join("memory.max"), MIB.to_string()).unwrap();
        std::fs::write(
            directory.join("cgroup.events"),
            format!("populated {populated}\n"),
        )
        .unwrap();
        std::fs::write(
            directory.join("memory.events"),
            format!("oom_kill {oom_kill}\n"),
        )
        .unwrap();
    }

    fn allocated_events(started: bool) -> Vec<JournalEvent> {
        let mut events = vec![
            JournalEvent::Admission {
                producer: "actor-1".into(),
                actor: "actor-1".into(),
                command: "command-1".into(),
                requested_bytes: MIB,
            },
            JournalEvent::Allocation {
                producer: "actor-1".into(),
                actor: "actor-1".into(),
                command: "command-1".into(),
                requested_bytes: MIB,
                allocation: "actor-1/command-1".into(),
            },
        ];
        if started {
            events.push(JournalEvent::Started {
                producer: "actor-1".into(),
                actor: "actor-1".into(),
                command: "command-1".into(),
            });
        }
        events
    }

    #[test]
    fn recovery_adopts_a_recorded_populated_allocation() {
        let root = tempfile::tempdir().unwrap();
        fake_allocation(root.path(), "actor-1", "command-1", 1);
        let owner = owner(root.path());

        owner.reconcile(allocated_events(false)).unwrap();

        assert_eq!(
            owner.status("actor-1", "command-1").unwrap(),
            CommandResourceStatus::Running
        );
        let observation = owner.observation();
        assert_eq!(observation.active, 1);
        assert_eq!(observation.retained_allocations, 1);
    }

    // Reproduces the classification miss from a live run: a child agent's
    // command was OOM-killed, but `status` was read the instant the process
    // a caller was waiting on exited, before the cgroup had fully drained
    // (`cgroup.events` `populated` still 1 — a grandchild, or a wrapper that
    // is not itself the OOM victim, can still be mid-exit). The old
    // `observe` only ever consulted `memory.events` `oom_kill` once
    // `populated` read 0, so a caller polling `status` synchronously right
    // after its own wait saw `Running` and fell back to the process's raw
    // exit code — `CommandExited(137)` instead of `CommandOutOfMemory`.
    // `memory.oom.group=1` means the kernel has already decided the fate of
    // the whole cgroup the moment `oom_kill` is nonzero; a caller must not
    // have to wait for every process to be reaped to learn that.
    #[test]
    fn oom_kill_is_visible_before_the_cgroup_drains() {
        let root = tempfile::tempdir().unwrap();
        // populated=1: the cgroup has not drained yet, exactly the state a
        // caller's `status` call can race against right after its own
        // process exits.
        fake_allocation_with_oom(root.path(), "actor-1", "command-1", 1, 1);
        let owner = owner(root.path());

        owner.reconcile(allocated_events(true)).unwrap();

        assert_eq!(
            owner.status("actor-1", "command-1").unwrap(),
            CommandResourceStatus::DrainingAfterOom,
            "an oom_kill already recorded must be surfaced even while the cgroup is still populated"
        );
        assert_eq!(owner.observation().active, 1);
    }

    #[test]
    fn recovery_retains_a_started_empty_allocation_as_unconfirmed() {
        let root = tempfile::tempdir().unwrap();
        fake_allocation(root.path(), "actor-1", "command-1", 0);
        let owner = owner(root.path());

        owner.reconcile(allocated_events(true)).unwrap();

        assert!(matches!(
            owner.status("actor-1", "command-1").unwrap(),
            CommandResourceStatus::CleanupUnconfirmed { .. }
        ));
        let observation = owner.observation();
        assert_eq!(observation.active, 1);
        assert_eq!(observation.retained_allocations, 1);
        assert_eq!(observation.cleanup_failures, 1);
    }

    #[test]
    fn recovery_retains_an_orphaned_allocation_without_inventing_ownership() {
        let root = tempfile::tempdir().unwrap();
        fake_allocation(root.path(), "actor-1", "command-1", 1);
        let owner = owner(root.path());

        owner.reconcile(Vec::new()).unwrap();

        assert!(owner.status("actor-1", "command-1").is_err());
        assert!(owner.has_unknown_orphan_custody());
        let observation = owner.observation();
        assert_eq!(observation.active, 0);
        assert_eq!(observation.retained_allocations, 1);
        assert_eq!(observation.cleanup_failures, 1);
    }

    #[tokio::test]
    async fn unknown_orphan_charges_capacity_without_claiming_an_unrelated_producer() {
        let root = tempfile::tempdir().unwrap();
        fake_allocation(root.path(), "unknown-owner", "unknown-command", 1);
        let owner = Arc::new(owner(root.path()));
        let bytes = owner.policy.capacity() - MIB;
        std::fs::write(
            root.path().join("unknown-owner/unknown-command/memory.max"),
            bytes.to_string(),
        )
        .unwrap();
        owner.reconcile(Vec::new()).unwrap();
        let client = CommandResourceClient::local(
            owner.clone(),
            CommandRunIdentity::new("unrelated".into(), 1).unwrap(),
        )
        .unwrap();
        let actor = CommandActorIdentity::new(0, 1);
        assert!(matches!(
            client.submit(&actor, "fits", MIB).await.unwrap(),
            CommandResourceStatus::Admitted { .. }
        ));
        assert_eq!(
            client.submit(&actor, "waits", MIB).await.unwrap(),
            CommandResourceStatus::Queued
        );
        let state = owner.state.lock();
        assert_eq!(state.orphan_custody.len(), 1);
        assert_eq!(state.entries.len(), 2);
        assert_eq!(state.producers.len(), 1);
        assert!(state
            .producers
            .values()
            .all(|record| record.identity.run.run == "unrelated"));
    }

    #[test]
    fn orphan_cleanup_retries_and_replays_without_command_admission() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("commands");
        std::fs::create_dir(&root).unwrap();
        fake_allocation(&root, "unknown-owner", "unknown-command", 1);
        let allocation = root.join("unknown-owner/unknown-command");
        let journal = directory.path().join("ownership.jsonl");
        let owner = owner_with_journal(&root, journal.clone());
        assert!(owner.has_unknown_orphan_custody());
        assert!(owner.state.lock().entries.is_empty());
        assert_eq!(
            std::fs::read_to_string(allocation.join("cgroup.kill")).unwrap(),
            "1"
        );
        drop(owner);
        let owner = owner_with_journal(&root, journal.clone());
        assert!(owner.has_unknown_orphan_custody());
        std::fs::write(allocation.join("cgroup.events"), "populated 0\n").unwrap();
        owner.observe();
        assert!(
            owner.has_unknown_orphan_custody(),
            "failed removal retains custody"
        );
        for entry in std::fs::read_dir(&allocation).unwrap() {
            std::fs::remove_file(entry.unwrap().path()).unwrap();
        }
        // Model successful kernel removal before the durable release append.
        std::fs::remove_dir(&allocation).unwrap();
        owner.observe();
        assert!(!owner.has_unknown_orphan_custody());
        drop(owner);
        let owner = owner_with_journal(&root, journal);
        assert!(!owner.has_unknown_orphan_custody());
        assert!(owner.state.lock().entries.is_empty());
    }

    #[test]
    fn missing_issued_allocation_confirms_cancellation_without_execution_success() {
        let root = tempfile::tempdir().unwrap();
        let owner = owner(root.path());
        owner.reconcile(allocated_events(true)).unwrap();
        assert_eq!(
            owner.cancel("actor-1", "command-1").unwrap(),
            CommandResourceStatus::Cancelled
        );
        assert_eq!(owner.observation().retained_allocations, 0);
    }

    #[test]
    fn v2_terminal_certifies_release_and_excludes_live_status() {
        use serde_json::{from_value, json, to_value};

        let original = json!({"event":"terminal", "producer":"actor-1", "actor":"actor-1",
                              "command":"command-1", "disposition":{"state":"resource_exhausted"}});
        let event = from_value::<JournalEvent>(original.clone()).unwrap();
        assert_eq!(to_value(&event).unwrap(), original);
        let JournalEvent::Terminal { disposition, .. } = event else {
            panic!("expected terminal row")
        };
        assert_eq!(
            CommandResourceStatus::from(disposition),
            CommandResourceStatus::ResourceExhausted {
                cleanup: OomCleanup::Released
            }
        );
        for status in [
            CommandResourceStatus::Running,
            CommandResourceStatus::DrainingAfterOom,
            CommandResourceStatus::ResourceExhausted {
                cleanup: OomCleanup::Unreported,
            },
            CommandResourceStatus::CleanupUnconfirmed {
                detail: "pending".into(),
            },
        ] {
            let mut invalid = original.clone();
            invalid["disposition"] = to_value(status).unwrap();
            assert!(from_value::<JournalEvent>(invalid).is_err());
        }
    }

    #[test]
    fn cancelling_a_drained_oom_allocation_preserves_observed_resource_exhaustion() {
        let root = tempfile::tempdir().unwrap();
        fake_allocation_with_oom(root.path(), "actor-1", "command-1", 1, 1);
        let owner = owner(root.path());
        owner.reconcile(allocated_events(true)).unwrap();
        let draining = owner.status("actor-1", "command-1").unwrap();
        assert_eq!(owner.observation().retained_allocations, 1);
        let directory = root.path().join("actor-1/command-1");
        // Simulate the kernel-confirmed removal after the observed OOM drains.
        for entry in std::fs::read_dir(&directory).unwrap() {
            std::fs::remove_file(entry.unwrap().path()).unwrap();
        }
        std::fs::remove_dir(&directory).unwrap();
        let drained = owner.cancel("actor-1", "command-1").unwrap();
        assert_eq!(draining, CommandResourceStatus::DrainingAfterOom);
        assert_eq!(
            drained,
            CommandResourceStatus::ResourceExhausted {
                cleanup: OomCleanup::Released
            }
        );
        assert_ne!(
            draining, drained,
            "the status must distinguish an OOM from its cleanup"
        );
        assert_eq!(owner.observation().retained_allocations, 0);
    }

    #[test]
    fn missing_control_file_does_not_confirm_allocation_absence() {
        let root = tempfile::tempdir().unwrap();
        fake_allocation(root.path(), "actor-1", "command-1", 1);
        let owner = owner(root.path());
        owner.reconcile(allocated_events(false)).unwrap();
        std::fs::remove_file(root.path().join("actor-1/command-1/cgroup.events")).unwrap();
        assert!(owner.cancel("actor-1", "command-1").is_err());
        assert_eq!(owner.observation().retained_allocations, 1);
    }

    #[test]
    fn delegation_reopens_matching_policy_and_refuses_changed_limits() {
        let directory = tempfile::tempdir().unwrap();
        let control = directory.path().join("control");
        let commands = directory.path().join("commands");
        std::fs::create_dir(&control).unwrap();
        std::fs::create_dir(&commands).unwrap();
        let policy = policy();
        std::fs::write(commands.join("memory.max"), policy.capacity().to_string()).unwrap();
        std::fs::write(
            commands.join("memory.swap.max"),
            policy.swap_max_bytes.to_string(),
        )
        .unwrap();
        std::fs::write(commands.join("cgroup.subtree_control"), "memory\n").unwrap();
        assert_eq!(
            prepare_delegation(directory.path(), &policy, true).unwrap(),
            commands
        );
        std::fs::write(commands.join("memory.max"), "1").unwrap();
        assert!(prepare_delegation(directory.path(), &policy, true).is_err());
        assert_eq!(
            std::fs::read_to_string(commands.join("memory.max")).unwrap(),
            "1"
        );
    }

    #[test]
    fn failed_setup_retains_the_unissued_allocation_until_cleanup() {
        let root = tempfile::tempdir().unwrap();
        let owner = owner(root.path());
        *owner.fail_next_control_write.lock() = Some("memory.max");
        let directory = root.path().join("actor-1/command-1");

        assert!(matches!(
            owner.submit("actor-1", "command-1", MIB).unwrap(),
            CommandResourceStatus::CleanupUnconfirmed { .. }
        ));
        assert!(directory.is_dir());
        assert_eq!(owner.observation().retained_allocations, 1);
        assert!(owner.acknowledge("actor-1", "command-1").is_err());
        assert!(owner.seal_producer("actor-1").is_err());

        std::fs::remove_dir(directory.join("memory.max")).unwrap();
        owner.observe();
        assert!(!directory.exists());
        assert_eq!(owner.observation().retained_allocations, 0);
        owner.acknowledge("actor-1", "command-1").unwrap();
        owner.seal_producer("actor-1").unwrap();
    }

    #[test]
    fn allocation_publication_and_cleanup_failure_reopen_as_unissued() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("commands");
        let journal_path = directory.path().join("ownership.jsonl");
        let owner = owner_with_journal(&root, journal_path.clone());
        owner.journal.lock().fail_next_allocation_append();
        owner
            .fail_next_allocation_cleanup
            .store(true, std::sync::atomic::Ordering::Relaxed);

        assert!(matches!(
            owner.submit("actor-1", "command-1", MIB).unwrap(),
            CommandResourceStatus::CleanupUnconfirmed { .. }
        ));
        let observation = owner.observation();
        assert_eq!(observation.active, 0);
        assert_eq!(observation.retained_allocations, 1);
        assert_eq!(observation.cleanup_failures, 1);
        assert!(
            owner.state.lock().entries[&validate_key("actor-1", "command-1").unwrap()]
                .directory()
                .is_some_and(|path| path.is_dir())
        );
        std::fs::write(
            root.join("actor-1/command-1/cgroup.events"),
            "populated 0\n",
        )
        .unwrap();
        std::fs::write(root.join("actor-1/command-1/memory.events"), "oom_kill 0\n").unwrap();
        drop(owner);

        let reopened = owner_with_journal(&root, journal_path);
        assert!(matches!(
            reopened.status("actor-1", "command-1").unwrap(),
            CommandResourceStatus::CleanupUnconfirmed { .. }
        ));
        let observation = reopened.observation();
        assert_eq!(observation.active, 0);
        assert_eq!(observation.retained_allocations, 1);
        assert_eq!(observation.cleanup_failures, 1);
    }

    #[cfg(test)]
    mod measurements {
        use super::*;

        #[test]
        #[ignore = "measurement harness; run explicitly at integration boundaries"]
        fn retained_history_does_not_scale_resource_polling() {
            fn rss_kib() -> u64 {
                std::fs::read_to_string("/proc/self/status")
                    .unwrap()
                    .lines()
                    .find_map(|line| line.strip_prefix("VmRSS:"))
                    .and_then(|value| value.split_whitespace().next())
                    .and_then(|value| value.parse().ok())
                    .unwrap_or(0)
            }
            fn poll(owner: &CommandResources, count: usize) -> u128 {
                let started = std::time::Instant::now();
                for _ in 0..count {
                    std::hint::black_box(owner.observation());
                }
                started.elapsed().as_nanos() / count as u128
            }

            let root = tempfile::tempdir().unwrap();
            let owner = owner(root.path());
            let empty_ns = poll(&owner, 2_000);
            let rss_before = rss_kib();
            {
                let mut state = owner.state.lock();
                for ordinal in 0..100_000 {
                    state.insert_entry(
                        validate_key("retired", &format!("command-{ordinal}")).unwrap(),
                        Entry::new(CommandResourceStatus::Completed, Some(MIB)),
                        false,
                    );
                }
            }
            let retained_ns = poll(&owner, 2_000);
            let observation = owner.observation();
            eprintln!(
                "resource_poll empty_ns={empty_ns} retained_ns={retained_ns} historical={} rss_delta_kib={}",
                observation.historical,
                rss_kib().saturating_sub(rss_before),
            );
            assert_eq!(observation.historical, 100_000);
            assert_eq!(observation.active, 0);
        }
    }
}

#[cfg(test)]
#[path = "command_resources/custody_tests.rs"]
mod custody_tests;

#[cfg(test)]
mod epoch_tests {
    use super::tests::{owner, owner_with_journal};
    use super::*;
    use proptest::prelude::*;

    fn run(name: &str, epoch: u64) -> CommandRunIdentity {
        CommandRunIdentity::new(name.into(), epoch).unwrap()
    }
    fn producer(run: CommandRunIdentity, id: u64) -> CommandProducerIdentity {
        CommandProducerIdentity {
            run,
            actor: CommandActorIdentity::new(id, 1),
        }
    }

    #[test]
    fn epoch_fence_precedes_cleanup_and_same_lease_retry_survives_reopen() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("commands");
        let journal = temporary.path().join("ownership.jsonl");
        let owner = owner_with_journal(&root, journal.clone());
        let old = run("first", 1);
        owner.admit_run(&old).unwrap();
        let identity = producer(old.clone(), 0);
        let key = owner.producer_key(&identity, true).unwrap();
        let status = owner.submit(&key, "running", MIB).unwrap();
        let CommandResourceStatus::Admitted { cgroup } = status else {
            panic!("{status:?}")
        };
        std::fs::write(cgroup.join("cgroup.events"), "populated 1\n").unwrap();
        std::fs::write(cgroup.join("memory.events"), "oom_kill 0\n").unwrap();
        owner.started(&key, "running").unwrap();
        let next = run("first", 2);
        assert!(owner.admit_run(&next).is_err());
        assert_eq!(owner.state.lock().run_epochs["first"], 2);
        assert!(owner.producer_key(&identity, true).is_err());
        assert!(owner.started(&key, "running").is_err());
        assert!(owner.admit_run(&old).is_err());
        // Retired clients may still inspect and cancel their retained exact handle.
        owner.status(&key, "running").unwrap();
        owner.cancel(&key, "running").unwrap();
        assert_eq!(
            std::fs::read_to_string(cgroup.join("cgroup.kill")).unwrap(),
            "1"
        );
        let other = run("unrelated", 1);
        owner.admit_run(&other).unwrap();
        owner.producer_key(&producer(other, 0), true).unwrap();
        drop(owner);

        let recovered = owner_with_journal(&root, journal.clone());
        assert!(recovered.admit_run(&next).is_err());
        assert!(recovered.producer_key(&identity, true).is_err());
        // Model the kernel-confirmed removal after the killed cgroup drains.
        for entry in std::fs::read_dir(&cgroup).unwrap() {
            std::fs::remove_file(entry.unwrap().path()).unwrap();
        }
        std::fs::remove_dir(&cgroup).unwrap();
        recovered.admit_run(&next).unwrap();
        recovered.admit_run(&next).unwrap();
        assert_eq!(
            recovered.state.lock().producers[&key].state,
            ProducerState::Sealed
        );
        assert!(recovered.producer_key(&identity, true).is_err());
        let successor = producer(next.clone(), 0);
        recovered.producer_key(&successor, true).unwrap();
        drop(recovered);
        let replayed = owner_with_journal(&root, journal);
        replayed.admit_run(&next).unwrap();
        replayed.producer_key(&successor, true).unwrap();
        assert!(replayed.admit_run(&old).is_err());
    }

    #[tokio::test]
    async fn local_and_remote_stale_clients_refuse_all_issuance_but_allow_observation() {
        let temporary = tempfile::tempdir().unwrap();
        let owner = Arc::new(owner(temporary.path()));
        let identity = run("shared", 1);
        let local = CommandResourceClient::local(owner.clone(), identity.clone()).unwrap();
        let socket = temporary.path().join("resource.sock");
        let listener = tokio::net::UnixListener::bind(&socket).unwrap();
        let server = tokio::spawn(service::serve(listener, owner.clone()));
        let remote = CommandResourceClient::connect(socket.clone(), identity, owner.policy())
            .await
            .unwrap();
        let actor = CommandActorIdentity::new(0, 1);
        let next = CommandResourceClient::connect(socket, run("shared", 2), owner.policy())
            .await
            .unwrap();
        for client in [local, remote] {
            assert!(client.actor_directory(&actor).await.is_err());
            assert!(client.submit(&actor, "late", MIB).await.is_err());
            assert!(client.acquire(&actor, "late-native").await.is_err());
            assert!(client.started(&actor, "late").await.is_err());
            let error = client
                .admit_actor()
                .await
                .err()
                .expect("stale actor admission denied");
            assert_eq!(error.kind(), std::io::ErrorKind::PermissionDenied);
            client.observation().await.unwrap();
            assert_eq!(
                client
                    .cancel(&actor, "cancel-after-retirement")
                    .await
                    .unwrap(),
                CommandResourceStatus::CancelledBeforeStart
            );
            client
                .status(&actor, "cancel-after-retirement")
                .await
                .unwrap();
        }
        next.actor_directory(&actor).await.unwrap();
        server.abort();
        assert!(server.await.unwrap_err().is_cancelled());
    }

    #[test]
    fn retiring_one_actor_does_not_fence_its_same_epoch_siblings() {
        let temporary = tempfile::tempdir().unwrap();
        let owner = owner(temporary.path());
        let identity = run("one", 1);
        owner.admit_run(&identity).unwrap();
        let first = producer(identity.clone(), 1);
        let key = owner.producer_key(&first, true).unwrap();
        owner.submit(&key, "job", MIB).unwrap();
        assert!(owner.seal_producer(&key).is_err());
        assert!(owner.producer_key(&first, true).is_err());
        owner.producer_key(&producer(identity, 2), true).unwrap();
    }

    #[test]
    fn run_epoch_histories_never_reopen_an_older_producer() {
        use proptest::test_runner::{Config, FileFailurePersistence, TestRunner};
        let mut config = Config::default();
        if std::env::var_os("PROPTEST_CASES").is_none() {
            config.cases = 96;
        }
        if let Some(path) = option_env!("TIDEPOOL_PROPTEST_REGRESSIONS") {
            config.failure_persistence = Some(Box::new(FileFailurePersistence::Direct(path)));
        }
        let mut config = proptest::test_runner::contextualize_config(config);
        config.source_file = Some(file!());
        config.test_name = Some(concat!(
            module_path!(),
            "::run_epoch_histories_never_reopen_an_older_producer"
        ));
        let cases = config.cases;
        let mut runner = TestRunner::new(config);
        let callbacks = std::cell::Cell::new(0usize);
        let coverage = std::cell::RefCell::new([0usize; 3]);
        let result = runner.run(
            &prop::collection::vec((0u8..3, 1u64..25), 1..80),
            |history| {
                callbacks.set(callbacks.get() + 1);
                let temporary = tempfile::tempdir().unwrap();
                let owner = owner(temporary.path());
                let mut maximum = [0u64; 3];
                for (selected, epoch) in history {
                    let selected = selected as usize;
                    let identity = run(&format!("run-{selected}"), epoch);
                    let expected = epoch >= maximum[selected];
                    coverage.borrow_mut()[if epoch < maximum[selected] {
                        0
                    } else if epoch == maximum[selected] {
                        1
                    } else {
                        2
                    }] += 1;
                    prop_assert_eq!(owner.admit_run(&identity).is_ok(), expected);
                    if expected {
                        maximum[selected] = epoch;
                    }
                    prop_assert_eq!(
                        owner.producer_key(&producer(identity, 0), true).is_ok(),
                        expected
                    );
                    for (other, current) in maximum.iter().enumerate() {
                        if *current > 0 {
                            prop_assert!(
                                owner
                                    .producer_key(
                                        &producer(run(&format!("run-{}", other), *current), 1),
                                        true
                                    )
                                    .is_ok(),
                                "unrelated run remains admitted"
                            );
                        }
                    }
                }
                Ok(())
            },
        );
        eprintln!("epoch campaign: configured_cases={cases}, callbacks_including_shrinking={}, stale_same_advanced={:?}", callbacks.get(), coverage.borrow());
        result.unwrap();
        assert!(
            coverage.borrow().iter().all(|count| *count > 0),
            "epoch transition coverage: {coverage:?}"
        );
    }

    #[test]
    fn recovered_unknown_completion_remains_unknown_until_explicit_cancellation() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("commands");
        let journal = temporary.path().join("ownership.jsonl");
        let owner = owner_with_journal(&root, journal.clone());
        let identity = run("interrupted", 1);
        owner.admit_run(&identity).unwrap();
        let key = owner.producer_key(&producer(identity, 0), true).unwrap();
        let CommandResourceStatus::Admitted { cgroup } = owner.submit(&key, "job", MIB).unwrap()
        else {
            panic!("admitted")
        };
        std::fs::write(cgroup.join("cgroup.events"), "populated 0\n").unwrap();
        std::fs::write(cgroup.join("memory.events"), "oom_kill 0\n").unwrap();
        owner.started(&key, "job").unwrap();
        drop(owner);
        let recovered = owner_with_journal(&root, journal.clone());
        assert!(matches!(
            recovered.status(&key, "job").unwrap(),
            CommandResourceStatus::CleanupUnconfirmed { .. }
        ));
        // The exact issued allocation was removed, but no exit result was retained.
        for entry in std::fs::read_dir(&cgroup).unwrap() {
            std::fs::remove_file(entry.unwrap().path()).unwrap();
        }
        std::fs::remove_dir(&cgroup).unwrap();
        assert_eq!(
            recovered.cancel(&key, "job").unwrap(),
            CommandResourceStatus::Cancelled
        );
        drop(recovered);
        let replayed = owner_with_journal(&root, journal);
        assert_eq!(
            replayed.status(&key, "job").unwrap(),
            CommandResourceStatus::Cancelled
        );
    }

    #[tokio::test]
    async fn protocol_and_policy_refusals_are_permanent_typed_errors() {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
        let temporary = tempfile::tempdir().unwrap();
        let owner = Arc::new(owner(temporary.path()));
        let socket = temporary.path().join("resource.sock");
        let listener = tokio::net::UnixListener::bind(&socket).unwrap();
        let server = tokio::spawn(service::serve(listener, owner.clone()));
        let mut stream = tokio::net::UnixStream::connect(&socket).await.unwrap();
        stream
            .write_all(b"{\"version\":1,\"request\":{\"operation\":\"policy\"}}\n")
            .await
            .unwrap();
        let mut response = String::new();
        tokio::io::BufReader::new(stream)
            .read_line(&mut response)
            .await
            .unwrap();
        let response: serde_json::Value = serde_json::from_str(&response).unwrap();
        assert_eq!(response["result"], "error");
        assert_eq!(response["value"]["kind"], "invalid_data");
        let mut different_policy = owner.policy().clone();
        different_policy.protected_bytes += MIB;
        let error =
            CommandResourceClient::connect(socket.clone(), run("policy", 1), &different_policy)
                .await
                .err()
                .unwrap();
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidData);
        CommandResourceClient::connect(socket.clone(), run("policy", 2), owner.policy())
            .await
            .unwrap();
        let error = CommandResourceClient::connect(socket, run("policy", 1), owner.policy())
            .await
            .err()
            .unwrap();
        assert_eq!(error.kind(), std::io::ErrorKind::PermissionDenied);
        server.abort();
        assert!(server.await.unwrap_err().is_cancelled());
    }

    #[test]
    fn uncertain_journal_cannot_reissue_an_existing_launch_grant() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("commands");
        let journal = temporary.path().join("ownership.jsonl");
        let owner = owner_with_journal(&root, journal);
        let identity = run("uncertain", 1);
        owner.admit_run(&identity).unwrap();
        let producer = producer(identity.clone(), 0);
        let key = owner.producer_key(&producer, true).unwrap();
        owner.submit(&key, "first", MIB).unwrap();
        owner.journal.lock().fail_next_allocation_append();
        owner.submit(&key, "uncertain", MIB).unwrap();
        assert!(owner.submit(&key, "first", MIB).is_err());
        assert!(owner.producer_directory(&producer).is_err());
        assert!(owner.admit_run(&identity).is_err());
    }
}
