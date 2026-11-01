//! Per-run limits below an already configured infrastructure slice.
use super::{HostFailurePolicy, SystemdSlice};
use crate::ProcessInvocation;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::{self, Read};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunResourceProfile {
    #[default]
    Ordinary,
    Diagnostic,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunResourceSelection {
    run_id: String,
    parent: SystemdSlice,
    slice: SystemdSlice,
    memory_bytes: u64,
    swap_bytes: u64,
    cpu_percent: u64,
    failure_unit: PathBuf,
}

#[derive(Clone, Debug, Serialize)]
pub struct RunResourceObservation {
    pub slice: SystemdSlice,
    pub cgroup: PathBuf,
    pub cgroup_device: u64,
    pub cgroup_inode: u64,
    pub memory_high: u64,
    pub memory_max: u64,
    pub memory_swap_max: u64,
    pub memory_current: u64,
    pub memory_peak: u64,
    pub memory_events: BTreeMap<String, u64>,
    pub memory_oom_group: bool,
    pub cpu_max: String,
}

/// A stable process observation, not a replacement for its owner's epoch proof.
#[derive(Clone, Debug, Serialize)]
pub struct RunProcessObservation {
    pub process_id: u32,
    pub start_ticks: u64,
    pub membership: PathBuf,
    pub resources: RunResourceObservation,
}

fn process_start_ticks(pid: u32) -> io::Result<u64> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat"))?;
    stat.rsplit_once(')')
        .and_then(|(_, fields)| fields.split_whitespace().nth(19))
        .and_then(|value| value.parse().ok())
        .ok_or_else(|| invalid(format!("invalid process start identity for pid={pid}")))
}

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

impl RunResourceProfile {
    pub fn select(
        self,
        parent: &SystemdSlice,
        run_id: &str,
        run_root: &Path,
    ) -> io::Result<Option<RunResourceSelection>> {
        if self == Self::Ordinary {
            return Ok(None);
        }
        if !run_root.is_absolute()
            || run_root.components().any(|part| {
                matches!(
                    part,
                    std::path::Component::ParentDir | std::path::Component::CurDir
                )
            })
        {
            return Err(invalid(
                "run resource artifact root must be absolute and normalized",
            ));
        }
        if run_id.len() != 36
            || !run_id.bytes().enumerate().all(|(index, b)| {
                if [8, 13, 18, 23].contains(&index) {
                    b == b'-'
                } else {
                    b.is_ascii_hexdigit()
                }
            })
        {
            return Err(invalid("run resource selection requires its issued UUID"));
        }
        let stem = parent
            .as_str()
            .strip_suffix(".slice")
            .expect("validated slice");
        let slice = format!("{stem}-run_{}.slice", run_id.replace('-', "_"))
            .try_into()
            .map_err(invalid)?;
        Ok(Some(RunResourceSelection {
            run_id: run_id.into(),
            parent: parent.clone(),
            slice,
            // This explicit diagnostic envelope is not a production default.
            memory_bytes: 24 * 1024 * 1024 * 1024,
            swap_bytes: 0,
            cpu_percent: 400,
            failure_unit: run_root.join(format!("exomonad-run-failed-{run_id}.target")),
        }))
    }
}

impl RunResourceSelection {
    pub fn validate(
        &self,
        parent: &SystemdSlice,
        run_id: &str,
        profile: RunResourceProfile,
        run_root: &Path,
    ) -> io::Result<()> {
        if profile.select(parent, run_id, run_root)?.as_ref() != Some(self) {
            return Err(invalid(
                "run resources differ from the frozen launch selection",
            ));
        }
        Ok(())
    }
    pub fn validate_record(&self, run_id: &str, run_root: &Path) -> io::Result<()> {
        self.validate(
            &self.parent,
            run_id,
            RunResourceProfile::Diagnostic,
            run_root,
        )
    }
    pub fn slice(&self) -> &SystemdSlice {
        &self.slice
    }
    pub fn host_failure_policy(&self) -> HostFailurePolicy {
        HostFailurePolicy::Stop
    }

    fn failure_name(&self) -> &str {
        self.failure_unit
            .file_name()
            .and_then(|value| value.to_str())
            .expect("validated failure artifact")
    }
    pub fn failure_coupled_host(&self, mut command: ProcessInvocation) -> ProcessInvocation {
        let boundary = command
            .args
            .iter()
            .position(|arg| arg == "--")
            .expect("owned systemd invocation");
        // Keep the manager's normal bounded stop grace: actor/application
        // shutdown and process exit must finish before canonical compiler close.
        // A diagnostic sub-budget here can turn intentional stop into OnFailure.
        // Binding to the exact once-only compiler scope closes the readiness-to-
        // host-start race: the manager refuses a lost scope and stops a host
        // that loses it. A failed scope is never recreated by this dependency.
        for property in [
            format!("OnFailure={}", self.failure_name()),
            format!("BindsTo=exomonad-compiler-{}.scope", self.run_id),
            format!("After=exomonad-compiler-{}.scope", self.run_id),
        ] {
            command
                .args
                .insert(boundary, format!("--property={property}"));
        }
        command
    }
    pub fn compiler_scope(&self, command: ProcessInvocation) -> ProcessInvocation {
        let mut invocation = self.slice.wrap(
            command,
            vec![
                format!("--unit=exomonad-compiler-{}.scope", self.run_id),
                "--property=OOMPolicy=kill".into(),
                format!("--property=OnFailure={}", self.failure_name()),
            ],
        );
        invocation.args.retain(|arg| arg != "--collect");
        invocation
    }

    fn controls(&self) -> io::Result<RunSliceControls<'_>> {
        self.validate_record(
            &self.run_id,
            self.failure_unit
                .parent()
                .ok_or_else(|| invalid("failure target lacks run root"))?,
        )?;
        Ok(RunSliceControls(self))
    }
    pub async fn admit(&self) -> io::Result<RunResourceObservation> {
        self.controls()?.admit().await
    }
    pub async fn observe(&self) -> io::Result<RunResourceObservation> {
        self.controls()?.observe().await
    }
    pub async fn verify_process(&self, pid: u32) -> io::Result<RunProcessObservation> {
        self.controls()?.verify_process(pid).await
    }
    pub async fn stop(&self) -> io::Result<()> {
        self.controls()?.stop().await
    }
}

// One synchronous-operation implementation; no additional persistent owner or
// production fixture authority is created for bounded controller acceptance.
struct RunSliceControls<'a>(&'a RunResourceSelection);
impl std::ops::Deref for RunSliceControls<'_> {
    type Target = RunResourceSelection;
    fn deref(&self) -> &Self::Target {
        self.0
    }
}
impl RunSliceControls<'_> {
    /// Configure and verify the empty run slice before either workload launches.
    /// A failed admission retains its selected unit and never authorizes work.
    pub async fn admit(&self) -> io::Result<RunResourceObservation> {
        self.refuse_existing_failure_target().await?;
        let parent = self.parent.inspect().await?;
        if self.memory_bytes == 0 || self.memory_bytes > parent.memory_max || self.cpu_percent == 0
        {
            return Err(invalid(format!("run budget exceeds configured parent or is empty: requested_memory={}, parent_max={}, requested_cpu_percent={}", self.memory_bytes, parent.memory_max, self.cpu_percent)));
        }
        let prior = systemctl(&[
            "show",
            self.slice.as_str(),
            "--property=ActiveState,ControlGroup",
        ])
        .await?;
        let properties = fields(&prior);
        if properties.get("ActiveState") != Some(&"inactive")
            || properties
                .get("ControlGroup")
                .is_some_and(|value| !value.is_empty())
        {
            return Err(invalid(
                "run slice already active; verify its retained owner instead of reconfiguring it",
            ));
        }
        systemctl(&[
            "set-property",
            "--runtime",
            self.slice.as_str(),
            &format!("MemoryHigh={}", self.memory_bytes),
            &format!("MemoryMax={}", self.memory_bytes),
            &format!("MemorySwapMax={}", self.swap_bytes),
            &format!("CPUQuota={}%", self.cpu_percent),
        ])
        .await?;
        systemctl(&["start", self.slice.as_str()]).await?;
        self.open_checked().await?;
        self.register_failure_target().await?;
        self.observe().await
    }

    fn failure_contents(&self) -> String {
        format!(
            "[Unit]\nDescription=Exomonad diagnostic run failure boundary {}\nConflicts={}\n",
            self.run_id,
            self.slice.as_str()
        )
    }

    async fn refuse_existing_failure_target(&self) -> io::Result<()> {
        match std::fs::symlink_metadata(&self.failure_unit) {
            Ok(_) => return Err(invalid(format!("refusing retained or foreign failure artifact {:?}; same-run diagnostic rearm is not supported", self.failure_unit))),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {},
            Err(error) => return Err(error),
        }
        let prior = systemctl(&[
            "show",
            self.failure_name(),
            "--property=LoadState,FragmentPath,ActiveState",
        ])
        .await?;
        if fields(&prior).get("LoadState") != Some(&"not-found") {
            return Err(invalid(format!(
                "refusing preexisting failure target {}: {prior}",
                self.failure_name()
            )));
        }
        Ok(())
    }

    async fn register_failure_target(&self) -> io::Result<()> {
        self.refuse_existing_failure_target().await?;
        if !tidepool_atomic_write::write_durable_new(
            &self.failure_unit,
            self.failure_contents().as_bytes(),
        )? {
            return Err(invalid(format!(
                "refusing existing failure target artifact {:?}",
                self.failure_unit
            )));
        }
        systemctl(&[
            "link",
            "--runtime",
            self.failure_unit
                .to_str()
                .ok_or_else(|| invalid("failure artifact is not UTF-8"))?,
        ])
        .await?;
        self.verify_failure_target().await
    }

    fn runtime_failure_link(&self) -> io::Result<PathBuf> {
        let runtime = std::env::var_os("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .ok_or_else(|| invalid("established absolute XDG_RUNTIME_DIR required"))?;
        Ok(runtime.join("systemd/user").join(self.failure_name()))
    }

    fn matches_failure_fragment(&self, fragment: &Path) -> bool {
        self.runtime_failure_link().is_ok_and(|link| {
            std::fs::read_link(&link).is_ok_and(|target| target == self.failure_unit)
                && (fragment == self.failure_unit || fragment == link)
        })
    }

    async fn verify_failure_retired(&self) -> io::Result<()> {
        let observed = systemctl(&[
            "show",
            self.failure_name(),
            "--property=FragmentPath,ActiveState",
        ])
        .await?;
        let link = self.runtime_failure_link()?;
        let link_absent = match std::fs::symlink_metadata(&link) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => true,
            Err(error) => return Err(error),
            Ok(_) => false,
        };
        if !link_absent
            || fields(&observed).get("FragmentPath") != Some(&"")
            || fields(&observed).get("ActiveState") != Some(&"inactive")
        {
            return Err(invalid(format!("failure target retirement unconfirmed: observed={observed:?}, expected_absent_link={link:?}, link_absent={link_absent}")));
        }
        Ok(())
    }

    async fn verify_failure_target(&self) -> io::Result<()> {
        let observed = systemctl(&[
            "show",
            self.failure_name(),
            "--property=LoadState,FragmentPath,Conflicts,DropInPaths",
        ])
        .await?;
        let values = fields(&observed);
        if values.get("LoadState") != Some(&"loaded")
            || values.get("DropInPaths") != Some(&"")
            || !values
                .get("FragmentPath")
                .is_some_and(|path| self.matches_failure_fragment(Path::new(path)))
            || !values.get("Conflicts").is_some_and(|units| {
                units
                    .split_whitespace()
                    .any(|unit| unit == self.slice.as_str())
            })
            || std::fs::read(&self.failure_unit)? != self.failure_contents().as_bytes()
        {
            return Err(invalid(format!("failure target ownership differs: observed={observed:?}, expected_artifact={:?}, expected_conflict={}", self.failure_unit, self.slice.as_str())));
        }
        Ok(())
    }

    async fn open_checked(&self) -> io::Result<RunCgroup> {
        let parent = self.parent.inspect().await?;
        let child = self.slice.inspect().await?;
        if child.cgroup.parent() != Some(parent.cgroup.as_path())
            || child.cgroup.file_name() != Some(std::ffi::OsStr::new(self.slice.as_str()))
            || child.memory_high != self.memory_bytes
            || child.memory_max != self.memory_bytes
            || child.swap_max != self.swap_bytes
        {
            return Err(invalid(format!(
                "run slice placement or limits differ: observed={child:?}; expected_parent={:?}, expected_child={}, expected_high={}, expected_max={}, expected_swap={}",
                parent.cgroup, self.slice.as_str(), self.memory_bytes, self.memory_bytes, self.swap_bytes
            )));
        }
        let relative = child
            .cgroup
            .strip_prefix("/")
            .map_err(|_| invalid("nonabsolute cgroup"))?;
        if !relative
            .components()
            .all(|part| matches!(part, std::path::Component::Normal(_)))
        {
            return Err(invalid("invalid manager cgroup path"));
        }
        let dir = rustix::fs::open(
            Path::new("/sys/fs/cgroup").join(relative),
            rustix::fs::OFlags::RDONLY
                | rustix::fs::OFlags::DIRECTORY
                | rustix::fs::OFlags::NOFOLLOW
                | rustix::fs::OFlags::CLOEXEC,
            rustix::fs::Mode::empty(),
        )?;
        let group = RunCgroup {
            dir: dir.into(),
            path: child.cgroup,
        };
        if group.number("memory.high")? != self.memory_bytes
            || group.number("memory.max")? != self.memory_bytes
            || group.number("memory.swap.max")? != self.swap_bytes
        {
            return Err(invalid(format!("kernel run limits differ at {:?}: current={}, high={}, max={}, swap={}; expected high=max={}, swap={}", group.path, group.number("memory.current")?, group.number("memory.high")?, group.number("memory.max")?, group.number("memory.swap.max")?, self.memory_bytes, self.swap_bytes)));
        }
        let cpu = group.read("cpu.max")?;
        let values = cpu
            .split_whitespace()
            .map(str::parse::<u64>)
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| invalid("run CPU quota is not finite"))?;
        if values.len() != 2
            || values[1]
                .checked_mul(self.cpu_percent)
                .and_then(|n| n.checked_div(100))
                != Some(values[0])
        {
            return Err(invalid(format!(
                "kernel CPU quota differs at {:?}: cpu.max={cpu:?}, expected_percent={}",
                group.path, self.cpu_percent
            )));
        }
        Ok(group)
    }

    async fn compiler_scope_state(&self) -> io::Result<String> {
        systemctl(&[
            "show",
            &format!("exomonad-compiler-{}.scope", self.run_id),
            "--property=LoadState,ActiveState,InvocationID,Result",
        ])
        .await
    }

    async fn running_compiler_epoch(&self) -> io::Result<String> {
        let observed = self.compiler_scope_state().await?;
        let values = fields(&observed);
        if values.get("ActiveState") != Some(&"active")
            || !values.get("InvocationID").is_some_and(|id| !id.is_empty())
        {
            return Err(invalid(format!(
                "exact run compiler scope is not active: {observed}"
            )));
        }
        Ok(values["InvocationID"].to_owned())
    }

    pub async fn observe(&self) -> io::Result<RunResourceObservation> {
        self.verify_failure_target().await?;
        // An initial empty budget legitimately precedes scope creation. A
        // retained terminal scope cannot become available through a later
        // empty-slice start; the once-only scope is the host's manager gate.
        let scope = self.compiler_scope_state().await?;
        let state = fields(&scope);
        if state.get("ActiveState") == Some(&"failed")
            || (state.get("InvocationID").is_some_and(|id| !id.is_empty())
                && state.get("ActiveState") != Some(&"active"))
        {
            return Err(invalid(format!(
                "run compiler scope already terminated: {scope}"
            )));
        }
        let state = systemctl(&["show", self.failure_name(), "--property=ActiveState"]).await?;
        if fields(&state).get("ActiveState") != Some(&"inactive") {
            return Err(invalid(format!("diagnostic run failure boundary already triggered; manual recovery required: {state}")));
        }
        let group = self.open_checked().await?;
        let oom_group = group.number("memory.oom.group")? == 1;
        let events = group
            .read("memory.events")?
            .lines()
            .map(|line| {
                let (key, value) = line
                    .split_once(' ')
                    .ok_or_else(|| invalid("invalid memory event"))?;
                Ok((
                    key.to_owned(),
                    value
                        .parse()
                        .map_err(|_| invalid("invalid memory event count"))?,
                ))
            })
            .collect::<io::Result<BTreeMap<String, u64>>>()?;
        let metadata = group.dir.metadata()?;
        Ok(RunResourceObservation {
            slice: self.slice.clone(),
            cgroup: group.path.clone(),
            cgroup_device: metadata.dev(),
            cgroup_inode: metadata.ino(),
            memory_high: group.number("memory.high")?,
            memory_max: group.number("memory.max")?,
            memory_swap_max: group.number("memory.swap.max")?,
            memory_current: group.number("memory.current")?,
            memory_peak: group.number("memory.peak")?,
            memory_events: events,
            memory_oom_group: oom_group,
            cpu_max: group.read("cpu.max")?,
        })
    }

    /// PID membership is an observation, not an owner/epoch credential.
    pub async fn verify_process(&self, pid: u32) -> io::Result<RunProcessObservation> {
        let compiler_epoch = self.running_compiler_epoch().await?;
        let start_ticks = process_start_ticks(pid)?;
        let group = self.observe().await?;
        let membership = std::fs::read_to_string(format!("/proc/{pid}/cgroup"))?;
        let path = membership
            .lines()
            .find_map(|line| line.strip_prefix("0::"))
            .map(PathBuf::from)
            .ok_or_else(|| {
                invalid(format!(
                    "unified process membership absent for pid={pid}: {membership:?}"
                ))
            })?;
        if !path.starts_with(&group.cgroup) {
            return Err(invalid(format!("selected run process pid={pid} is outside issued budget {:?}; observed_membership={path:?}", group.cgroup)));
        }
        let current_membership = std::fs::read_to_string(format!("/proc/{pid}/cgroup"))?;
        if process_start_ticks(pid)? != start_ticks
            || current_membership != membership
            || self.running_compiler_epoch().await? != compiler_epoch
        {
            return Err(invalid(format!(
                "process identity or membership changed during verification for pid={pid}"
            )));
        }
        Ok(RunProcessObservation {
            process_id: pid,
            start_ticks,
            membership: path,
            resources: group,
        })
    }

    /// This observes unit retirement only; native/compiler cleanup stays with
    /// its existing owner and must be confirmed independently.
    pub async fn stop(&self) -> io::Result<()> {
        let prior = systemctl(&[
            "show",
            self.slice.as_str(),
            "--property=ActiveState,ControlGroup",
        ])
        .await?;
        let properties = fields(&prior);
        if properties.get("ActiveState") != Some(&"inactive")
            || properties
                .get("ControlGroup")
                .is_some_and(|value| !value.is_empty())
        {
            self.open_checked().await?;
        }
        let receipt = self.failure_unit.with_extension("retired.json");
        let expected_receipt = serde_json::to_vec(self.0)?;
        let already_retired = match std::fs::read(&receipt) {
            Ok(bytes) if bytes == expected_receipt => true,
            Ok(_) => return Err(invalid("run resource retirement receipt differs")),
            Err(error) if error.kind() == io::ErrorKind::NotFound => false,
            Err(error) => return Err(error),
        };
        if already_retired {
            self.verify_failure_retired().await?;
        } else {
            self.verify_failure_target().await?;
        }
        systemctl(&["stop", self.slice.as_str()]).await?;
        if !already_retired {
            systemctl(&["stop", self.failure_name()]).await?;
            systemctl(&["disable", "--runtime", self.failure_name()]).await?;
            self.verify_failure_retired().await?;
            tidepool_atomic_write::write_durable(&receipt, &expected_receipt)?;
        }
        let result = systemctl(&[
            "show",
            self.slice.as_str(),
            "--property=ActiveState,ControlGroup",
        ])
        .await?;
        let properties = fields(&result);
        if properties.get("ActiveState") != Some(&"inactive")
            || properties
                .get("ControlGroup")
                .is_some_and(|value| !value.is_empty())
        {
            return Err(invalid("run slice retirement is unconfirmed"));
        }
        Ok(())
    }
}

struct RunCgroup {
    dir: std::fs::File,
    path: PathBuf,
}
impl RunCgroup {
    fn read(&self, name: &str) -> io::Result<String> {
        let fd = rustix::fs::openat(
            &self.dir,
            name,
            rustix::fs::OFlags::RDONLY | rustix::fs::OFlags::NOFOLLOW | rustix::fs::OFlags::CLOEXEC,
            rustix::fs::Mode::empty(),
        )?;
        let mut file = std::fs::File::from(fd);
        let mut text = String::new();
        file.read_to_string(&mut text)?;
        Ok(text.trim().to_owned())
    }
    fn number(&self, name: &str) -> io::Result<u64> {
        self.read(name)?
            .parse()
            .map_err(|_| invalid(format!("invalid {name}")))
    }
}
fn fields(text: &str) -> BTreeMap<&str, &str> {
    text.lines()
        .filter_map(|line| line.split_once('='))
        .collect()
}

#[allow(
    clippy::disallowed_methods,
    reason = "short systemd unit configuration/observation through its owning manager"
)]
pub(super) async fn systemctl(args: &[&str]) -> io::Result<String> {
    #[cfg(test)]
    let executable = std::env::var_os("TIDEPOOL_TEST_SYSTEMCTL")
        .ok_or_else(|| invalid("declared systemctl is required"))?;
    #[cfg(not(test))]
    let executable = "systemctl";
    let result = tokio::process::Command::new(executable)
        .arg("--user")
        .args(args)
        .output()
        .await?;
    if !result.status.success() {
        return Err(io::Error::other(format!(
            "systemctl {args:?}: {}",
            String::from_utf8_lossy(&result.stderr)
        )));
    }
    String::from_utf8(result.stdout).map_err(|_| invalid("non-UTF8 systemd observation"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    const RUN: &str = "01234567-89ab-4cde-8123-456789abcdef";

    #[test]
    fn diagnostic_profile_is_canonical_and_ordinary_is_unchanged() {
        let parent: SystemdSlice = "tidepool-completion-build.slice"
            .to_owned()
            .try_into()
            .unwrap();
        assert!(RunResourceProfile::Ordinary
            .select(&parent, RUN, Path::new("/tmp/exomonad-budget-policy"))
            .unwrap()
            .is_none());
        let selection = RunResourceProfile::Diagnostic
            .select(&parent, RUN, Path::new("/tmp/exomonad-budget-policy"))
            .unwrap()
            .unwrap();
        assert_eq!(selection.memory_bytes, 25_769_803_776);
        assert_eq!(selection.swap_bytes, 0);
        assert_eq!(selection.cpu_percent, 400);
        assert_eq!(
            selection.slice.as_str(),
            "tidepool-completion-build-run_01234567_89ab_4cde_8123_456789abcdef.slice"
        );
        selection
            .validate_record(RUN, Path::new("/tmp/exomonad-budget-policy"))
            .unwrap();
        for mutate in [0, 1, 2] {
            let mut wire = serde_json::to_value(&selection).unwrap();
            match mutate {
                0 => wire["memory_bytes"] = serde_json::json!(96 * 1024 * 1024_u64),
                1 => wire["slice"] = serde_json::json!("tidepool-completion-build.slice"),
                _ => wire["run_id"] = serde_json::json!("aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee"),
            }
            let forged: RunResourceSelection = serde_json::from_value(wire).unwrap();
            assert!(forged
                .validate_record(RUN, Path::new("/tmp/exomonad-budget-policy"))
                .is_err());
        }
        assert!(RunResourceProfile::Diagnostic
            .select(
                &parent,
                "bad/name",
                Path::new("/tmp/exomonad-budget-policy")
            )
            .is_err());
        let command = ProcessInvocation {
            program: "/fixture".into(),
            args: vec!["literal".into()],
        };
        let service = selection.slice.supervised_service(
            "host-test",
            command,
            &BTreeMap::new(),
            &Default::default(),
            &Default::default(),
            HostFailurePolicy::Stop,
        );
        assert!(service.args.contains(&"--property=Restart=no".into()));
        assert!(service.args.contains(&"--property=OOMPolicy=kill".into()));
        assert!(!service.args.contains(&"--collect".into()));
        assert!(!service
            .args
            .contains(&"--property=Restart=on-failure".into()));
    }

    #[tokio::test]
    async fn forged_public_budget_refuses_before_contacting_manager() {
        let parent = SystemdSlice::default();
        let mut selection = RunResourceProfile::Diagnostic
            .select(&parent, RUN, Path::new("/tmp/exomonad-budget-policy"))
            .unwrap()
            .unwrap();
        selection.memory_bytes = 1;
        assert!(selection
            .admit()
            .await
            .unwrap_err()
            .to_string()
            .contains("frozen launch selection"));
        assert!(selection
            .observe()
            .await
            .unwrap_err()
            .to_string()
            .contains("frozen launch selection"));
        assert!(selection
            .stop()
            .await
            .unwrap_err()
            .to_string()
            .contains("frozen launch selection"));
    }

    #[tokio::test]
    async fn diagnostic_envelope_is_verified_before_any_workload() {
        let parent: SystemdSlice = "tidepool-completion-build.slice"
            .to_owned()
            .try_into()
            .unwrap();
        let run = uuid::Uuid::new_v4().to_string();
        let directory = tempfile::tempdir().unwrap();
        let selection = RunResourceProfile::Diagnostic
            .select(&parent, &run, directory.path())
            .unwrap()
            .unwrap();
        let observation = selection.admit().await.unwrap();
        let result = async {
            let link = selection.controls()?.runtime_failure_link()?;
            if std::fs::read_link(&link)? != selection.failure_unit {
                return Err(invalid("fixture link was not issued by selected owner"));
            }
            let foreign = directory.path().join("foreign.target");
            std::fs::write(&foreign, b"[Unit]\nDescription=Foreign fixture artifact\n")?;
            std::fs::remove_file(&link)?;
            std::os::unix::fs::symlink(&foreign, &link)?;
            let fragment_rejected = !selection
                .controls()?
                .matches_failure_fragment(&selection.failure_unit);
            let refused = selection.stop().await;
            let preserved = std::fs::read_link(&link).ok();
            if preserved.as_ref() == Some(&foreign) {
                std::fs::remove_file(&link)?;
            } else if std::fs::symlink_metadata(&link).is_ok() {
                return Err(invalid("fixture link has an unknown replacement"));
            }
            systemctl(&[
                "link",
                "--runtime",
                selection.failure_unit.to_str().unwrap(),
            ])
            .await?;
            if !fragment_rejected || refused.is_ok() || preserved.as_ref() != Some(&foreign) {
                return Err(invalid("foreign runtime link was accepted or mutated"));
            }
            systemctl(&[
                "set-property",
                "--runtime",
                selection.slice.as_str(),
                "MemoryHigh=1",
            ])
            .await?;
            let refused = selection.observe().await.unwrap_err().to_string();
            systemctl(&[
                "set-property",
                "--runtime",
                selection.slice.as_str(),
                "MemoryHigh=25769803776",
            ])
            .await?;
            if !refused.contains("memory_high: 1") || !refused.contains("expected_high=25769803776")
            {
                return Err(invalid(format!(
                    "refusal omitted expected/observed values: {refused}"
                )));
            }
            selection.observe().await
        }
        .await;
        let cleanup = selection.stop().await;
        eprintln!(
            "diagnostic_empty_envelope {} cleanup={cleanup:?}",
            serde_json::to_string(&observation).unwrap()
        );
        let observed = result.unwrap();
        cleanup.unwrap();
        assert_eq!(observed.memory_high, 25_769_803_776);
        assert_eq!(observed.memory_max, 25_769_803_776);
        assert_eq!(observed.memory_swap_max, 0);
        assert!(
            !observed.memory_oom_group,
            "slice grouping is manager-owned; target owns failure stop"
        );
        selection.stop().await.unwrap();
    }

    // No compiler/source authority is manufactured: these are bounded real
    // leaf processes exercising the same private manager/controller operations.
    #[tokio::test]
    async fn tiny_aggregate_budget_stops_both_leaves_without_restarting_or_stopping_sibling() {
        exercise_tiny_budget(TinyScenario::OomWithHost).await;
    }

    #[tokio::test]
    async fn compiler_failure_before_host_stops_its_run_without_starting_host() {
        exercise_tiny_budget(TinyScenario::OomBeforeHost).await;
    }

    #[tokio::test]
    async fn graceful_host_stop_preserves_compiler_scope_for_its_owner() {
        exercise_tiny_budget(TinyScenario::GracefulHostStop).await;
    }

    #[tokio::test]
    async fn host_failure_still_stops_compiler_scope_without_restarting() {
        exercise_tiny_budget(TinyScenario::HostFailure).await;
    }

    #[derive(Clone, Copy)]
    enum TinyScenario {
        OomWithHost,
        OomBeforeHost,
        GracefulHostStop,
        HostFailure,
    }

    #[allow(
        clippy::disallowed_methods,
        reason = "owned bounded systemd acceptance fixtures with explicit manager cleanup"
    )]
    async fn exercise_tiny_budget(scenario: TinyScenario) {
        let launch_host = !matches!(scenario, TinyScenario::OomBeforeHost);
        let parent: SystemdSlice = "tidepool-completion-build.slice"
            .to_owned()
            .try_into()
            .unwrap();
        let run = uuid::Uuid::new_v4().to_string();
        let directory = tempfile::tempdir().unwrap();
        let mut selection = RunResourceProfile::Diagnostic
            .select(&parent, &run, directory.path())
            .unwrap()
            .unwrap();
        // 96MiB contains two small native helper processes; the compiler-role
        // helper touches up to128MiB to force a bounded aggregate trip.
        selection.memory_bytes = 96 * 1024 * 1024;
        selection.cpu_percent = 100;
        let owner = RunSliceControls(&selection);
        let host_unit = format!("exomonad-budget-host-{run}.service");
        let compiler_unit = format!("exomonad-compiler-{run}.scope");
        let sibling_unit = format!("exomonad-budget-sibling-{run}.service");
        let executable = std::env::current_exe().unwrap();
        let helper = |role: &str| {
            let command = ProcessInvocation {
                program: executable.display().to_string(),
                args: vec![
                    "--exact".into(),
                    "systemd_slice::run_resources::tests::process_helpers::resource_leaf".into(),
                    "--ignored".into(),
                    "--nocapture".into(),
                ],
            };
            let environment = BTreeMap::from([
                (
                    "EXOMONAD_BUDGET_TEST_DIRECTORY".into(),
                    directory.path().display().to_string(),
                ),
                ("EXOMONAD_BUDGET_TEST_ROLE".into(), role.into()),
                (
                    "EXOMONAD_BUDGET_TEST_GRACEFUL_MS".into(),
                    if role == "host" && matches!(scenario, TinyScenario::GracefulHostStop) {
                        "3000"
                    } else {
                        "0"
                    }
                    .into(),
                ),
            ]);
            let mut launch = if role == "compiler" {
                selection.compiler_scope(command)
            } else {
                let slice = if role == "sibling" {
                    &parent
                } else {
                    &selection.slice
                };
                let unit = if role == "sibling" {
                    &sibling_unit
                } else {
                    &host_unit
                };
                slice.supervised_service(
                    unit,
                    command,
                    &environment,
                    &Default::default(),
                    &Default::default(),
                    HostFailurePolicy::Stop,
                )
            };
            if role == "host" {
                launch = selection.failure_coupled_host(launch);
            }
            let boundary = launch.args.iter().position(|arg| arg == "--").unwrap();
            launch
                .args
                .insert(boundary, "--property=RuntimeMaxSec=20s".into());
            (launch, environment)
        };
        let roles: &[&str] = if launch_host {
            &["compiler", "host", "sibling"]
        } else {
            &["compiler", "sibling"]
        };
        let mut children = Vec::new();
        let outcome: io::Result<()> = async {
            owner.admit().await?;
            for &role in roles {
                let (launch, environment) = helper(role);
                let child = tokio::process::Command::new(std::env::var_os("TIDEPOOL_TEST_SYSTEMD_RUN").ok_or_else(|| invalid("declared systemd-run required"))?)
                    .args(launch.args).envs(environment).spawn()?;
                children.push(child);
                if role == "compiler" {
                    let ready_by = tokio::time::Instant::now() + Duration::from_secs(5);
                    while !directory.path().join("compiler.json").exists() {
                        if tokio::time::Instant::now() >= ready_by { return Err(invalid("compiler scope did not enter before host launch")); }
                        tokio::time::sleep(Duration::from_millis(20)).await;
                    }
                }
            }
            let deadline = tokio::time::Instant::now() + Duration::from_secs(12);
            let mut processes = BTreeMap::new();
            for &role in roles {
                let path = directory.path().join(format!("{role}.json"));
                while !path.exists() || !directory.path().join(format!("{role}.heartbeat")).exists() {
                    if tokio::time::Instant::now() >= deadline { return Err(invalid("fixture did not enter its actual unit")); }
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
                let entry: serde_json::Value = serde_json::from_slice(&std::fs::read(path)?)?;
                let pid = entry["pid"].as_u64().ok_or_else(|| invalid("fixture PID absent"))? as u32;
                processes.insert(role, (pid, process_start_ticks(pid)?));
                if role != "sibling" { owner.verify_process(pid).await?; }
                else if Path::new(entry["cgroup"].as_str().unwrap()).starts_with(&owner.observe().await?.cgroup) {
                    return Err(invalid("sibling accidentally entered the run budget"));
                }
            }
            let before = owner.observe().await?;
            let compiler_epoch = systemctl(&["show", &compiler_unit, "--property=InvocationID"]).await?;
            let sibling_before = std::fs::read_to_string(directory.path().join("sibling.heartbeat"))?;
            if matches!(scenario, TinyScenario::GracefulHostStop) {
                let started = tokio::time::Instant::now();
                systemctl(&["stop", &host_unit]).await?;
                let elapsed = started.elapsed();
                let host = systemctl(&["show", &host_unit, "--property=ActiveState,Result,NRestarts"]).await?;
                let compiler = systemctl(&["show", &compiler_unit, "--property=ActiveState,Result,InvocationID,TimeoutStopUSec"]).await?;
                let target = systemctl(&["show", selection.failure_name(), "--property=ActiveState"]).await?;
                let verified = owner.verify_process(processes["compiler"].0).await;
                eprintln!("graceful_host_stop {}", serde_json::json!({"run":run,"elapsed_ms":elapsed.as_millis(),"host":host,"compiler_before_owner_close":compiler,"compiler_epoch":compiler_epoch,"target":target,"compiler_verified":verified.is_ok()}));
                if elapsed < Duration::from_secs(3) || fields(&host).get("ActiveState") != Some(&"inactive")
                    || fields(&host).get("Result") != Some(&"success") || fields(&host).get("NRestarts") != Some(&"0")
                    || fields(&target).get("ActiveState") != Some(&"inactive")
                    || fields(&compiler).get("InvocationID") != fields(&compiler_epoch).get("InvocationID") {
                    return Err(invalid("intentional graceful host stop triggered failure coupling or changed compiler epoch"));
                }
                verified?;
                // This is the fixture process's own close protocol, not a
                // manufactured native compiler retirement certificate.
                std::fs::write(directory.path().join("compiler.close"), b"close")?;
                loop {
                    let state = systemctl(&["show", &compiler_unit, "--property=ActiveState,Result"]).await?;
                    if fields(&state).get("ActiveState") == Some(&"inactive") && fields(&state).get("Result") == Some(&"success") { break; }
                    if tokio::time::Instant::now() >= deadline { return Err(invalid("fixture compiler owner close did not settle")); }
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
                let sibling_after = std::fs::read_to_string(directory.path().join("sibling.heartbeat"))?;
                if sibling_before.parse::<u64>().map_err(|_| invalid("invalid heartbeat"))? >= sibling_after.parse::<u64>().map_err(|_| invalid("invalid heartbeat"))? { return Err(invalid("unrelated sibling made no progress")); }
                return Ok(());
            }
            if matches!(scenario, TinyScenario::HostFailure) {
                std::fs::write(directory.path().join("host.fail"), b"fail")?;
            } else {
                std::fs::write(directory.path().join("allocate"), b"go")?;
            }
            loop {
                let host = systemctl(&["show", &host_unit, "--property=ActiveState,Result"]).await?;
                let compiler = systemctl(&["show", &compiler_unit, "--property=ActiveState,Result"]).await?;
                if matches!(scenario, TinyScenario::HostFailure) {
                    if fields(&host).get("Result") == Some(&"exit-code") { break; }
                } else if fields(&host).get("Result") == Some(&"oom-kill") || fields(&compiler).get("Result") == Some(&"oom-kill") { break; }
                if tokio::time::Instant::now() >= deadline { return Err(invalid("bounded allocation did not produce manager-confirmed OOM")); }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            tokio::time::sleep(Duration::from_secs(3)).await;
            let host = systemctl(&["show", &host_unit, "--property=ActiveState,Result,NRestarts"]).await?;
            let compiler = systemctl(&["show", &compiler_unit, "--property=ActiveState,Result"]).await?;
            let sibling = systemctl(&["show", &sibling_unit, "--property=ActiveState,MainPID"]).await?;
            let target = systemctl(&["show", selection.failure_name(), "--property=ActiveState"]).await?;
            let slice = systemctl(&["show", selection.slice.as_str(), "--property=ActiveState,ControlGroup"]).await?;
            eprintln!("run_budget_acceptance {}", serde_json::json!({"run":run,"helpers_entered":roles.len(),"processes":processes,"before":before,"host":host,"compiler":compiler,"sibling":sibling,"target":target,"slice":slice}));
            if fields(&target).get("ActiveState") != Some(&"active")
                || fields(&slice).get("ActiveState") != Some(&"inactive") || fields(&slice).get("ControlGroup") != Some(&"") {
                return Err(invalid("manager failure target did not retire exact run slice"));
            }
            if owner.admit().await.is_ok() { return Err(invalid("triggered run was implicitly readmitted")); }
            if systemctl(&["show", selection.failure_name(), "--property=ActiveState"]).await? != target { return Err(invalid("refused admission cleared retained failure target")); }
            if (launch_host && fields(&host).get("NRestarts") != Some(&"0")) || !matches!(fields(&host).get("ActiveState"), Some(&"inactive" | &"failed"))
                || !matches!(fields(&compiler).get("ActiveState"), Some(&"inactive" | &"failed")) || fields(&sibling).get("ActiveState") != Some(&"active") {
                return Err(invalid("OOM containment or no-restart/sibling control failed"));
            }
            for child in &mut children { child.try_wait()?; }
            for &role in roles.iter().filter(|role| **role != "sibling") {
                let (pid, ticks) = processes[role];
                match process_start_ticks(pid) {
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {},
                    Ok(current) if current != ticks => {},
                    other => return Err(invalid(format!("original {role} process termination unconfirmed: {other:?}"))),
                }
            }
            if !launch_host {
                let (launch, environment) = helper("host");
                let result = tokio::time::timeout(Duration::from_secs(5), tokio::process::Command::new(std::env::var_os("TIDEPOOL_TEST_SYSTEMD_RUN").ok_or_else(|| invalid("declared systemd-run required"))?)
                    .args(launch.args).envs(environment).output()).await.map_err(|_| invalid("late host refusal was not bounded"))??;
                let current_epoch = systemctl(&["show", &compiler_unit, "--property=InvocationID"]).await?;
                let host_execution = systemctl(&["show", &host_unit, "--property=LoadState,ActiveState,ExecMainPID,ExecMainStartTimestampMonotonic"]).await?;
                eprintln!("late_host_refusal {}", serde_json::json!({"run":run,"client_success":result.status.success(),"stderr":String::from_utf8_lossy(&result.stderr),"compiler_epoch_before":compiler_epoch,"compiler_epoch_after":current_epoch,"host_execution":host_execution}));
                // systemd-run --wait can return0 after a dependency job fails.
                // The manager's execution fields and independent helper entry
                // establish whether the requested process actually ran.
                if directory.path().join("host.json").exists() || compiler_epoch != current_epoch
                    || !fields(&compiler_epoch).get("InvocationID").is_some_and(|id| !id.is_empty())
                    || fields(&host_execution).get("ExecMainPID") != Some(&"0")
                    || fields(&host_execution).get("ExecMainStartTimestampMonotonic") != Some(&"0") {
                    return Err(invalid("late host executed or changed the selected compiler epoch"));
                }
                let scope = owner.compiler_scope_state().await?;
                if fields(&scope).get("ActiveState") != Some(&"failed") || fields(&scope).get("Result") != Some(&"oom-kill")
                    || owner.observe().await.is_ok() || owner.verify_process(processes["compiler"].0).await.is_ok() {
                    return Err(invalid(format!("terminal compiler scope became available after late host attempt: {scope}")));
                }
            }
            let (sibling_pid, sibling_ticks) = processes["sibling"];
            if process_start_ticks(sibling_pid)? != sibling_ticks
                || fields(&sibling).get("MainPID").copied() != Some(sibling_pid.to_string().as_str()) {
                return Err(invalid("original sibling process identity changed"));
            }
            let sibling_after = std::fs::read_to_string(directory.path().join("sibling.heartbeat"))?;
            if sibling_before.parse::<u64>().map_err(|_| invalid("invalid sibling heartbeat"))?
                >= sibling_after.parse::<u64>().map_err(|_| invalid("invalid sibling heartbeat"))? {
                return Err(invalid("sibling made no progress after aggregate OOM"));
            }
            Ok(())
        }.await;
        // All exact units are ours, with an independent20s watchdog. Preserve
        // the action error until cleanup observations have also been collected.
        let cleanup = owner.stop().await;
        let sibling_cleanup = systemctl(&["stop", &sibling_unit]).await;
        for mut child in children {
            let _ = child.wait().await;
        }
        eprintln!(
            "run_budget_cleanup action={outcome:?} slice={cleanup:?} sibling={sibling_cleanup:?}"
        );
        outcome.unwrap();
        cleanup.unwrap();
        sibling_cleanup.unwrap();
        owner.stop().await.unwrap();
    }

    mod process_helpers {
        use super::*;
        use std::sync::atomic::{AtomicBool, Ordering};
        static TERMINATING: AtomicBool = AtomicBool::new(false);

        extern "C" fn request_termination(_: libc::c_int) {
            TERMINATING.store(true, Ordering::Relaxed);
        }
        #[test]
        #[ignore = "support process invoked only by the bounded resource owner"]
        fn resource_leaf() {
            let directory = PathBuf::from(
                std::env::var_os("EXOMONAD_BUDGET_TEST_DIRECTORY")
                    .expect("owned fixture directory"),
            );
            let role = std::env::var("EXOMONAD_BUDGET_TEST_ROLE").unwrap();
            assert!(["host", "compiler", "sibling"].contains(&role.as_str()));
            let graceful_ms = std::env::var("EXOMONAD_BUDGET_TEST_GRACEFUL_MS")
                .unwrap_or_else(|_| "0".into())
                .parse::<u64>()
                .unwrap();
            assert!(graceful_ms == 0 || (role == "host" && graceful_ms == 3000));
            if graceful_ms != 0 {
                // SAFETY: this isolated helper installs a C-ABI handler which
                // only sets a lock-free flag; all waiting happens in its loop.
                assert_ne!(
                    unsafe {
                        libc::signal(
                            libc::SIGTERM,
                            request_termination as *const () as libc::sighandler_t,
                        )
                    },
                    libc::SIG_ERR
                );
            }
            let cgroup = std::fs::read_to_string("/proc/self/cgroup")
                .unwrap()
                .lines()
                .find_map(|line| line.strip_prefix("0::"))
                .unwrap()
                .to_owned();
            tidepool_atomic_write::write_best_effort(
                &directory.join(format!("{role}.json")),
                &serde_json::to_vec(&serde_json::json!({"pid":std::process::id(),"cgroup":cgroup}))
                    .unwrap(),
            )
            .unwrap();
            let deadline = std::time::Instant::now() + Duration::from_secs(15);
            let mut chunks = Vec::new();
            let mut heartbeat = 0_u64;
            while std::time::Instant::now() < deadline {
                if TERMINATING.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(graceful_ms));
                    return;
                }
                if role == "compiler" && directory.join("compiler.close").exists() {
                    return;
                }
                if role == "host" && directory.join("host.fail").exists() {
                    std::process::exit(42);
                }
                if role == "compiler" && directory.join("allocate").exists() {
                    for _ in 0..128 {
                        let mut chunk = vec![0_u8; 1024 * 1024];
                        for byte in chunk.iter_mut().step_by(4096) {
                            *byte = 7;
                        }
                        chunks.push(chunk);
                    }
                    panic!("aggregate budget failed to contain bounded allocator");
                }
                tidepool_atomic_write::write_best_effort(
                    &directory.join(format!("{role}.heartbeat")),
                    heartbeat.to_string().as_bytes(),
                )
                .unwrap();
                heartbeat += 1;
                std::thread::sleep(Duration::from_millis(20));
            }
            panic!("owned fixture watchdog expired");
        }
    }
}
