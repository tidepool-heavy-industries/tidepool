//! Workspace-authored inputs selected once for an entire Exomonad run.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use exomonad_workspace::{
    authored_workspace_root, capture_sources, inspect_sources, provides_module,
    resolve_source_roots,
};
use serde::{Deserialize, Serialize};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

/// Immutable workspace inputs captured once when a fresh run is admitted.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct FrozenWorkspace {
    #[serde(default)]
    version: u32,
    #[serde(default)]
    identity: String,
    pub(crate) include: Vec<PathBuf>,
    pub(crate) modules: Vec<String>,
    #[serde(default)]
    pub(crate) checks: Vec<String>,
    #[serde(default)]
    pub(crate) spec: Option<String>,
    pub(crate) prompts: BTreeMap<String, String>,
    #[serde(default, with = "super::inference_selection::models_config")]
    pub(crate) models: BTreeMap<String, exomonad_actor::Model>,
    #[serde(default)]
    pub(crate) model_catalog: Option<super::model_catalog::ResolvedCatalog>,
    pub(crate) execution: super::execution_policy::ExecutionPolicy,
    files: BTreeMap<PathBuf, String>,
    config: String,
    library_identity: String,
    #[serde(default)]
    core_identity: String,
    #[serde(default)]
    runtime_libraries: [PathBuf; 2],
    /// Detect added Haskell modules as well as edits to recorded files.
    #[serde(default)]
    runtime_capture_identity: String,
    runtime_orchestration: PathBuf,
}

impl FrozenWorkspace {
    /// Capture inputs for a new run. Existing selections are never replaced.
    pub(crate) fn capture(workspace: &Path, run_root: &Path) -> Result<Self> {
        Self::capture_with_sources(
            workspace,
            run_root,
            crate::haskell_sources::runtime_source_roots,
        )
    }

    pub(crate) fn capture_for_check(workspace: &Path, run_root: &Path) -> Result<Self> {
        Self::capture_with_sources(
            workspace,
            run_root,
            crate::haskell_sources::builtin_source_roots,
        )
    }

    fn capture_with_sources(
        workspace: &Path,
        run_root: &Path,
        sources: impl FnOnce() -> Result<[PathBuf; 2]>,
    ) -> Result<Self> {
        let directory = run_root.join("workspace");
        let manifest = directory.join("selection.json");
        match std::fs::symlink_metadata(&manifest) {
            Ok(_) => return Err("run already has a workspace selection".into()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        Self::capture_inputs(workspace, run_root, sources()?)
    }

    /// Reopen only this run's retained inputs. Loss or corruption is a refusal;
    /// editable project files never supply replacement state during recovery.
    pub(crate) fn reopen(run_root: &Path) -> Result<Self> {
        let directory = run_root.join("workspace");
        let manifest = directory.join("selection.json");
        if !std::fs::symlink_metadata(&manifest)?.file_type().is_file() {
            return Err("run workspace selection is not a regular file".into());
        }
        let bytes = std::fs::read(&manifest)?;
        let selection: serde_json::Value = serde_json::from_slice(&bytes)?;
        if selection.get("tools").is_some_and(|tools| !tools.is_null()) {
            return Err("frozen workspace uses obsolete [haskell] tools; migrate to spec = 'Module.agentSpec' with agentSpec = defaultSpec { specTools = yourTools }, then start a new run".into());
        }
        if selection.get("version").and_then(serde_json::Value::as_u64) != Some(13) {
            return Err("unsupported frozen workspace format; start a new run or use the matching binary for this selection".into());
        }
        let frozen: Self = serde_json::from_value(selection).map_err(|error| {
            format!("invalid frozen workspace selection; start a new run: {error}")
        })?;
        let captured_config: super::ExomonadConfig = toml::from_str(&frozen.config)?;
        if frozen.execution != captured_config.execution {
            return Err(
                "frozen execution policy differs from captured launch configuration".into(),
            );
        }
        if serde_json::to_value(&frozen.model_catalog)?
            != serde_json::to_value(captured_config.resolved_catalog()?)?
        {
            return Err("frozen model catalog differs from captured launch configuration".into());
        }
        if frozen.library_identity != crate::haskell_sources::source_identity()? {
            return Err(
                "frozen workspace library differs from this build; start a new swarm".into(),
            );
        }
        if frozen.core_identity != generated_core_identity()? {
            return Err(
                "frozen workspace generated Core differs from this build; start a new swarm".into(),
            );
        }
        if frozen.modules != captured_config.haskell.modules
            || frozen.checks != captured_config.haskell.checks
            || frozen.spec != captured_config.haskell.spec
            || serde_json::to_value(&frozen.models)?
                != serde_json::to_value(&captured_config.models)?
        {
            return Err("frozen workspace metadata differs from captured configuration".into());
        }
        let capture_root = directory.canonicalize()?;
        if frozen.include.is_empty() {
            return Err("frozen workspace lacks its generated resource root".into());
        }
        for root in frozen
            .include
            .iter()
            .chain(std::iter::once(&frozen.runtime_orchestration))
        {
            if root.canonicalize()? != *root || !root.starts_with(&capture_root) {
                return Err("frozen workspace source root is outside its original capture".into());
            }
        }
        let runtime_roots = frozen.runtime_libraries.clone();
        for (root, sentinel) in runtime_roots
            .iter()
            .zip(["Tidepool/Prelude.hs", "Tidepool/Check.hs"])
        {
            if !root.canonicalize()?.starts_with(&capture_root) || !root.join(sentinel).is_file() {
                return Err("frozen runtime library is outside its run capture".into());
            }
        }

        crate::haskell_sources::verify_runtime_capture(
            &runtime_roots,
            &frozen.runtime_capture_identity,
        )?;
        let captured_identity = tidepool_toolchain::cache::source_roots_identity(
            crate::haskell_sources::DEV_SOURCE_DOMAIN,
            &runtime_roots,
        )?;
        if captured_identity != frozen.runtime_capture_identity {
            return Err("frozen runtime library source changed".into());
        }
        for (relative, hash) in &frozen.files {
            if relative.is_absolute()
                || relative
                    .components()
                    .any(|part| !matches!(part, std::path::Component::Normal(_)))
            {
                return Err("frozen workspace file inventory escapes its capture".into());
            }
            let bytes = std::fs::read(directory.join(relative))?;
            if blake3::hash(&bytes).to_hex().as_str() != hash {
                return Err(
                    format!("frozen workspace input changed: {}", relative.display()).into(),
                );
            }
        }

        for root in frozen
            .include
            .iter()
            .chain(std::iter::once(&frozen.runtime_orchestration))
            .chain(runtime_roots.iter())
        {
            let relative = root.strip_prefix(&capture_root)?;
            let expected = frozen
                .files
                .iter()
                .filter_map(|(path, hash)| {
                    path.strip_prefix(relative)
                        .ok()
                        .map(|path| (path.to_path_buf(), hash.clone()))
                })
                .collect::<BTreeMap<_, _>>();
            if inspect_sources(root)? != expected {
                return Err(format!(
                    "frozen workspace input inventory changed: {}",
                    relative.display()
                )
                .into());
            }
        }
        let authored = frozen
            .captured_source_roots()
            .iter()
            .map(|root| inspect_sources(root))
            .collect::<Result<Vec<_>>>()?;
        if workspace_identity(
            &frozen.config,
            &frozen.library_identity,
            &frozen.core_identity,
            &frozen.prompts,
            &authored,
            &inspect_sources(&frozen.runtime_orchestration)?,
        )? != frozen.identity
        {
            return Err(
                "frozen workspace identity differs from retained configuration and source".into(),
            );
        }
        let generated = tidepool_mcp::ensure_effects_module(
            &crate::actor_host::exomonad_effect_declarations(),
        )?;
        if inspect_sources(&frozen.runtime_orchestration)?
            != inspect_sources(&generated.orchestration)?
        {
            return Err("frozen workspace orchestration differs from this build".into());
        }
        Ok(frozen)
    }

    fn capture_inputs(
        workspace: &Path,
        run_root: &Path,
        runtime_sources: [PathBuf; 2],
    ) -> Result<Self> {
        let directory = run_root.join("workspace");
        let manifest = directory.join("selection.json");
        let (config, config_text) = super::read_project_config(workspace)?;
        for (alias, model) in &config.models {
            if alias.trim().is_empty() || model.value().trim().is_empty() {
                return Err("model aliases and provider model names must be non-empty".into());
            }
        }
        let model_catalog = config.resolved_catalog()?;
        let runtime_identity = crate::haskell_sources::runtime_capture_identity(&runtime_sources)?;
        std::fs::create_dir_all(&directory)?;
        let mut files = BTreeMap::new();
        let mut include = Vec::new();
        // Failed captures have no manifest. A retry selects fresh directories,
        // so deleted modules from a partial attempt cannot remain importable.
        let capture = uuid::Uuid::new_v4();
        let roots = resolve_source_roots(workspace, &config.haskell)?;
        for (index, source) in roots.iter().enumerate() {
            let relative = PathBuf::from(format!("sources/{capture}/{index}"));
            capture_sources(source, &relative, &directory, &mut files)?;
            include.push(directory.join(relative));
        }
        let runtime_libraries = capture_runtime_libraries(
            &runtime_sources,
            &runtime_identity,
            &directory,
            capture,
            &mut files,
        )?;
        let generated = tidepool_mcp::ensure_effects_module(
            &crate::actor_host::exomonad_effect_declarations(),
        )?;
        let generated_root = PathBuf::from(format!("generated/{capture}"));
        let orchestration = generated_root.join("orchestration");
        capture_sources(
            &generated.orchestration,
            &orchestration,
            &directory,
            &mut files,
        )?;
        let runtime_orchestration = directory.join(orchestration);
        config.haskell.validate_captured(&include)?;
        let prompts = config.prompts.read(workspace)?;
        let library_identity = crate::haskell_sources::source_identity()?;
        let core_identity = generated_core_identity()?;
        let authored = include
            .iter()
            .map(|root| inspect_sources(root))
            .collect::<Result<Vec<_>>>()?;
        let identity = workspace_identity(
            &config_text,
            &library_identity,
            &core_identity,
            &prompts,
            &authored,
            &inspect_sources(&runtime_orchestration)?,
        )?;
        let workspace_root = authored_workspace_root(&config.haskell.source_roots);
        let resources = resource_module(
            &identity,
            &workspace_root,
            &config.haskell.modules,
            &prompts,
        );
        let resources_root = generated_root.join("resources");
        let resources_path = resources_root.join("Exomonad/Workspace.hs");
        std::fs::create_dir_all(directory.join(&resources_root).join("Exomonad"))?;
        tidepool_atomic_write::write_durable(
            &directory.join(&resources_path),
            resources.as_bytes(),
        )?;
        files.insert(
            resources_path,
            blake3::hash(resources.as_bytes()).to_hex().to_string(),
        );
        if let Some(catalog) = &model_catalog {
            let source = catalog.render_haskell_models()?;
            let path = resources_root.join("Exomonad/Models.hs");
            tidepool_atomic_write::write_durable(&directory.join(&path), source.as_bytes())?;
            files.insert(path, blake3::hash(source.as_bytes()).to_hex().to_string());
        }
        include.push(directory.join(resources_root));
        let frozen = Self {
            version: 13,
            identity,
            include,
            modules: config.haskell.modules,
            checks: config.haskell.checks,
            spec: config.haskell.spec,
            prompts,
            models: config.models,
            model_catalog,
            execution: config.execution,
            files,
            config: config_text,
            library_identity,
            core_identity,
            runtime_libraries,
            runtime_capture_identity: runtime_identity,
            runtime_orchestration,
        };
        tidepool_atomic_write::write_durable(&manifest, &serde_json::to_vec_pretty(&frozen)?)?;
        Ok(frozen)
    }

    pub(crate) fn runtime_orchestration(&self) -> PathBuf {
        self.runtime_orchestration.clone()
    }

    pub(crate) fn cell_cpu_limit(&self) -> std::time::Duration {
        self.execution.cell_cpu_seconds.duration()
    }

    pub(crate) fn workspace_resources(&self) -> PathBuf {
        self.include
            .last()
            .expect("validated workspace resource root")
            .clone()
    }

    pub(crate) fn identity(&self) -> &str {
        &self.identity
    }

    pub(crate) fn runtime_stdlib(&self) -> PathBuf {
        self.runtime_libraries[0].clone()
    }

    pub(crate) fn runtime_actors(&self) -> PathBuf {
        self.runtime_libraries[1].clone()
    }

    /// This run's verified capture of the workspace's source roots, in search
    /// order. The generated resources directory `freeze` appends is not one of
    /// them: it holds the workspace interface, not authored source.
    pub(crate) fn captured_source_roots(&self) -> &[PathBuf] {
        &self.include[..self.include.len().saturating_sub(1)]
    }

    /// Whether this run's captured source carries a module, wherever it came
    /// from — an authored root or a pinned flake input.
    ///
    /// The Jev authoring surface is the case this exists for. It is pinned
    /// source a project opts into through `[haskell.flake_sources]`, not part
    /// of the Tidepool library, so the workbench offers it under `J` only
    /// where the project supplies it and a run without it compiles unchanged.
    pub(crate) fn provides_module(&self, module: &str) -> bool {
        provides_module(self.captured_source_roots(), module)
    }

    pub(crate) fn import_modules(&self) -> impl Iterator<Item = &str> {
        std::iter::once("Exomonad.Workspace").chain(self.modules.iter().map(String::as_str))
    }

    pub(crate) fn config(&self) -> Result<super::ExomonadConfig> {
        let mut config: super::ExomonadConfig = toml::from_str(&self.config)?;
        config.apply_inference()?;
        config.launch.validate()?;
        Ok(config)
    }
}

fn workspace_identity(
    config: &str,
    library: &str,
    core: &str,
    prompts: &BTreeMap<String, String>,
    authored: &[BTreeMap<PathBuf, String>],
    orchestration: &BTreeMap<PathBuf, String>,
) -> Result<String> {
    Ok(blake3::hash(&serde_json::to_vec(&(
        config,
        library,
        core,
        prompts,
        authored,
        orchestration,
    ))?)
    .to_hex()
    .to_string())
}

fn generated_core_identity() -> Result<String> {
    let root = tidepool_mcp::ensure_effects_core_module()?;
    Ok(root
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or("generated Core directory has no valid name")?
        .to_owned())
}

fn resource_module(
    identity: &str,
    workspace_root: &str,
    modules: &[String],
    prompts: &BTreeMap<String, String>,
) -> String {
    let literal = |value: &str| {
        format!(
            "\"{}\"",
            tidepool_runtime::session::escape_workbench_haskell_string(value)
        )
    };
    let module_names = modules
        .iter()
        .map(|name| literal(name))
        .collect::<Vec<_>>()
        .join(", ");
    let entries = prompts
        .iter()
        .map(|(name, body)| format!("({}, {})", literal(name), literal(body)))
        .collect::<Vec<_>>()
        .join(",\n  ");
    format!(
        "{}\nworkspaceIdentity = {}\nworkspaceRoot = {}\nworkspaceModules = [{}]\nworkspacePrompts = [{}]\n",
        include_str!("workspace.hs"),
        literal(identity),
        literal(workspace_root),
        module_names,
        entries
    )
}

pub(super) struct CompilerReadObserver;

impl exomonad_workspace::SourceReadObserver for CompilerReadObserver {
    fn checkpoint(&self) -> std::io::Result<()> {
        tidepool_extract_cmd::compiler_host_checkpoint()
    }

    fn record_read(&self, first_read: bool, bytes: u64) {
        use tidepool_toolchain::timing::{record_host_work, HostWorkCounter};
        if first_read {
            record_host_work(HostWorkCounter::ColdSourceFile, 1);
        }
        record_host_work(HostWorkCounter::ColdSourceByte, bytes);
    }
}

fn capture_runtime_libraries(
    sources: &[PathBuf; 2],
    expected_identity: &str,
    directory: &Path,
    capture: uuid::Uuid,
    files: &mut BTreeMap<PathBuf, String>,
) -> Result<[PathBuf; 2]> {
    let relative = [
        PathBuf::from(format!("libraries/{capture}/stdlib")),
        PathBuf::from(format!("libraries/{capture}/actors")),
    ];
    for (source, path) in sources.iter().zip(&relative) {
        capture_sources(source, path, directory, files)?;
    }
    let captured = [directory.join(&relative[0]), directory.join(&relative[1])];
    let captured_identity = tidepool_toolchain::cache::source_roots_identity(
        crate::haskell_sources::DEV_SOURCE_DOMAIN,
        &captured,
    )?;
    let source_identity = tidepool_toolchain::cache::source_roots_identity(
        crate::haskell_sources::DEV_SOURCE_DOMAIN,
        sources,
    )?;
    if captured_identity != expected_identity || source_identity != expected_identity {
        return Err("runtime Haskell library changed during run capture".into());
    }
    crate::haskell_sources::verify_runtime_capture(&captured, expected_identity)?;
    Ok(captured)
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::disallowed_methods,
        reason = "test: launches short-lived git one-shots to build fixture repositories"
    )]
    use super::*;
    use exomonad_workspace::{
        nix_bin, read_captured_source_files, CapturedSourceReadBudget, HaskellConfig, PromptConfig,
    };

    #[test]
    fn compiler_source_reads_bound_oversize_and_shared_root_retention() {
        use tidepool_toolchain::timing::{HostWorkCounter, HostWorkObservation};
        let first = tempfile::tempdir().unwrap();
        let second = tempfile::tempdir().unwrap();
        std::fs::write(first.path().join("Module.hs"), [b'a'; 16]).unwrap();
        std::fs::write(second.path().join("Module.hs"), [b'b'; 16]).unwrap();
        let headers = (std::mem::size_of::<(PathBuf, String)>()
            + std::mem::size_of::<(PathBuf, std::sync::Arc<[u8]>)>()
            + 64
            + 2 * "Module.hs".len()) as u64;
        let mut budget = CapturedSourceReadBudget::new(2 * headers + 24);
        let observed = HostWorkObservation::new();
        let (_, retained) = observed
            .scope(|| read_captured_source_files(first.path(), &mut budget, &CompilerReadObserver))
            .unwrap();
        assert_eq!(retained[Path::new("Module.hs")].as_ref(), &[b'a'; 16]);
        let refusal = observed.scope(|| {
            read_captured_source_files(second.path(), &mut budget, &CompilerReadObserver)
        });
        assert!(
            refusal.is_err(),
            "two roots share one allowance; 32 body bytes cannot fit 24"
        );
        assert_eq!(
            observed.snapshot().get(HostWorkCounter::ColdSourceByte),
            25,
            "only the remaining allowance plus one refusal byte is read"
        );
        assert_eq!(observed.snapshot().get(HostWorkCounter::ColdSourceFile), 2);

        std::fs::write(second.path().join("Module.hs"), vec![b'x'; 1024 * 1024]).unwrap();
        let mut small = CapturedSourceReadBudget::new(headers + 3);
        let observed = HostWorkObservation::new();
        assert!(observed
            .scope(|| read_captured_source_files(second.path(), &mut small, &CompilerReadObserver))
            .is_err());
        assert_eq!(
            observed.snapshot().get(HostWorkCounter::ColdSourceByte),
            4,
            "an oversized file must not be read or allocated in full before refusal"
        );

        std::fs::write(second.path().join("Module.hs"), []).unwrap();
        let mut no_record = CapturedSourceReadBudget::new(headers - 1);
        let observed = HostWorkObservation::new();
        assert!(observed
            .scope(|| read_captured_source_files(
                second.path(),
                &mut no_record,
                &CompilerReadObserver
            ))
            .is_err());
        assert_eq!(
            observed.snapshot().get(HostWorkCounter::ColdSourceFile),
            0,
            "even empty body records consume path and header allowance before IO"
        );
    }

    // Workspace tests supply a private selection mirror. Production constructs
    // that mirror only from the toolchain's admitted immutable module package.
    #[test]
    fn capture_retry_does_not_resurrect_deleted_modules_from_an_incomplete_attempt() {
        let project = tempfile::tempdir().unwrap();
        let run = tempfile::tempdir().unwrap();
        let authored = project.path().join(".exomonad");
        std::fs::create_dir(&authored).unwrap();
        std::fs::write(authored.join("config.toml"), "[defaults]\nmodel = 'gpt-6-sol'\n[haskell]\nsource_roots = ['.']\nmodules = ['Required']\n").unwrap();
        std::fs::write(authored.join("Old.hs"), "module Old where\n").unwrap();
        assert!(FrozenWorkspace::capture(project.path(), run.path()).is_err());
        assert!(!run.path().join("workspace/selection.json").exists());
        std::fs::remove_file(authored.join("Old.hs")).unwrap();
        std::fs::write(authored.join("Required.hs"), "module Required where\n").unwrap();
        let captured = FrozenWorkspace::capture(project.path(), run.path()).unwrap();
        assert!(captured.captured_source_roots()[0]
            .join("Required.hs")
            .is_file());
        assert!(!captured.captured_source_roots()[0].join("Old.hs").exists());
        assert_eq!(
            std::fs::read_dir(run.path().join("workspace/sources"))
                .unwrap()
                .count(),
            2
        );
        assert_eq!(
            FrozenWorkspace::reopen(run.path()).unwrap().identity(),
            captured.identity()
        );
    }

    #[test]
    fn reopening_lost_or_invalid_selection_never_captures_editable_source() {
        use std::os::unix::fs::PermissionsExt;
        let project = tempfile::tempdir().unwrap();
        let run = tempfile::tempdir().unwrap();
        let authored = project.path().join(".exomonad");
        std::fs::create_dir(&authored).unwrap();
        std::fs::write(
            authored.join("config.toml"),
            "[defaults]\nmodel = 'gpt-6-sol'\n",
        )
        .unwrap();
        let before = tidepool_extract_cmd::extract_spawn_count();
        assert!(FrozenWorkspace::reopen(run.path()).is_err());
        assert!(!run.path().join("workspace").exists());
        let frozen = FrozenWorkspace::capture(project.path(), run.path()).unwrap();
        let manifest = run.path().join("workspace/selection.json");
        let bytes = std::fs::read(&manifest).unwrap();
        assert!(FrozenWorkspace::capture(project.path(), run.path()).is_err());
        std::fs::write(authored.join("config.toml"), "broken editable config").unwrap();
        assert_eq!(
            FrozenWorkspace::reopen(run.path()).unwrap().identity(),
            frozen.identity()
        );
        std::fs::remove_file(&manifest).unwrap();
        assert!(FrozenWorkspace::reopen(run.path()).is_err());
        assert!(!manifest.exists());
        std::os::unix::fs::symlink(run.path().join("absent"), &manifest).unwrap();
        assert!(FrozenWorkspace::reopen(run.path()).is_err());
        std::fs::remove_file(&manifest).unwrap();
        std::fs::create_dir(&manifest).unwrap();
        assert!(FrozenWorkspace::reopen(run.path()).is_err());
        std::fs::remove_dir(&manifest).unwrap();
        std::fs::write(&manifest, b"malformed selection").unwrap();
        assert!(FrozenWorkspace::reopen(run.path()).is_err());
        std::fs::write(&manifest, &bytes).unwrap();
        std::fs::set_permissions(&manifest, std::fs::Permissions::from_mode(0)).unwrap();
        assert_eq!(
            std::fs::read(&manifest).unwrap_err().kind(),
            std::io::ErrorKind::PermissionDenied
        );
        assert!(FrozenWorkspace::reopen(run.path()).is_err());
        std::fs::set_permissions(&manifest, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(std::fs::read(&manifest).unwrap(), bytes);
        let mut altered: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        altered["config"] =
            serde_json::json!(format!("{}\n# retained config changed\n", frozen.config));
        std::fs::write(&manifest, serde_json::to_vec(&altered).unwrap()).unwrap();
        assert!(FrozenWorkspace::reopen(run.path())
            .unwrap_err()
            .to_string()
            .contains("identity differs"));
        altered = serde_json::from_slice(&bytes).unwrap();
        altered["prompts"] = serde_json::json!({"agent": "changed retained prompt"});
        std::fs::write(&manifest, serde_json::to_vec(&altered).unwrap()).unwrap();
        assert!(FrozenWorkspace::reopen(run.path())
            .unwrap_err()
            .to_string()
            .contains("identity differs"));
        std::fs::write(&manifest, &bytes).unwrap();
        let added = frozen.workspace_resources().join("Added.hs");
        std::fs::write(&added, "module Added where\n").unwrap();
        assert!(FrozenWorkspace::reopen(run.path())
            .unwrap_err()
            .to_string()
            .contains("inventory changed"));
        std::fs::remove_file(added).unwrap();
        std::fs::remove_dir_all(frozen.runtime_actors()).unwrap();
        assert!(FrozenWorkspace::reopen(run.path()).is_err());
        assert_eq!(std::fs::read(&manifest).unwrap(), bytes);
        assert_eq!(tidepool_extract_cmd::extract_spawn_count(), before);
    }

    #[test]
    fn runtime_libraries_are_captured_and_changed_sources_refuse_publication() {
        let root = tempfile::tempdir().unwrap();
        let selected = crate::haskell_sources::runtime_source_roots().unwrap();
        let relative = [PathBuf::from("stdlib"), PathBuf::from("actors")];
        for (source, path) in selected.iter().zip(&relative) {
            capture_sources(source, path, root.path(), &mut BTreeMap::new()).unwrap();
        }
        let sources = relative.map(|path| root.path().join(path));
        let prelude = sources[0].join("Tidepool/Prelude.hs");
        let original = std::fs::read_to_string(&prelude).unwrap();
        let expected = tidepool_toolchain::cache::source_roots_identity(
            crate::haskell_sources::DEV_SOURCE_DOMAIN,
            &sources,
        )
        .unwrap();
        let destination = root.path().join("run");
        let captured = capture_runtime_libraries(
            &sources,
            &expected,
            &destination,
            uuid::Uuid::new_v4(),
            &mut BTreeMap::new(),
        )
        .unwrap();
        std::fs::write(prelude, format!("{original}\n-- changed after capture\n")).unwrap();
        assert_eq!(
            std::fs::read_to_string(captured[0].join("Tidepool/Prelude.hs")).unwrap(),
            original
        );
        let refused = capture_runtime_libraries(
            &sources,
            &expected,
            &destination,
            uuid::Uuid::new_v4(),
            &mut BTreeMap::new(),
        )
        .unwrap_err();
        assert_eq!(
            refused.to_string(),
            "runtime Haskell library changed during run capture"
        );
    }

    #[test]
    fn frozen_runtime_library_mutation_fails_host_load() {
        let project = tempfile::tempdir().unwrap();
        let run = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(project.path().join(".exomonad")).unwrap();
        std::fs::write(
            project.path().join(".exomonad/config.toml"),
            "[defaults]\nmodel = 'gpt-6-sol'\n",
        )
        .unwrap();
        let selected = FrozenWorkspace::capture(project.path(), run.path()).unwrap();
        std::fs::write(
            selected.runtime_stdlib().join("Tidepool/Prelude.hs"),
            "mutated",
        )
        .unwrap();
        assert!(FrozenWorkspace::reopen(run.path()).is_err());
    }

    #[test]
    fn frozen_spec_selection_accepts_null_tools_and_rejects_obsolete_tools() {
        let project = tempfile::tempdir().unwrap();
        let run = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(project.path().join(".exomonad")).unwrap();
        std::fs::write(
            project.path().join(".exomonad/config.toml"),
            "[defaults]\nmodel = 'gpt-6-sol'\n[haskell]\nspec = 'Project.Spec.agentSpec'\n",
        )
        .unwrap();
        let selected = FrozenWorkspace::capture(project.path(), run.path()).unwrap();
        let manifest = run.path().join("workspace/selection.json");
        let mut selection: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&manifest).unwrap()).unwrap();
        assert_eq!(selection["version"], 13);
        selection["tools"] = serde_json::Value::Null;
        std::fs::write(&manifest, serde_json::to_vec(&selection).unwrap()).unwrap();
        let retained = FrozenWorkspace::reopen(run.path()).unwrap();
        assert_eq!(retained.spec, selected.spec);
        assert_eq!(retained.identity, selected.identity);
        selection["tools"] = serde_json::json!("Project.Tools.tools");
        std::fs::write(&manifest, serde_json::to_vec(&selection).unwrap()).unwrap();
        let error = FrozenWorkspace::reopen(run.path()).unwrap_err().to_string();
        assert!(
            error.contains("frozen workspace uses obsolete [haskell] tools"),
            "{error}"
        );
        assert!(error.contains("then start a new run"), "{error}");
    }

    #[test]
    fn execution_policy_is_frozen_and_old_or_tampered_selections_are_refused() {
        let project = tempfile::tempdir().unwrap();
        let run = tempfile::tempdir().unwrap();
        let next_run = tempfile::tempdir().unwrap();
        let authored = project.path().join(".exomonad");
        std::fs::create_dir_all(&authored).unwrap();
        let config = authored.join("config.toml");
        std::fs::write(&config, "[defaults]\nmodel = 'gpt-6-sol'\n").unwrap();
        let selected = FrozenWorkspace::capture(project.path(), run.path()).unwrap();
        assert_eq!(
            selected.cell_cpu_limit(),
            std::time::Duration::from_secs(60)
        );
        std::fs::write(
            &config,
            "[defaults]\nmodel = 'gpt-6-sol'\n[execution]\ncell_cpu_seconds = 15\n",
        )
        .unwrap();
        let reopened = FrozenWorkspace::reopen(run.path()).unwrap();
        assert_eq!(reopened.cell_cpu_limit(), selected.cell_cpu_limit());
        let next = FrozenWorkspace::capture(project.path(), next_run.path()).unwrap();
        assert_eq!(next.cell_cpu_limit(), std::time::Duration::from_secs(15));
        assert_ne!(next.identity, selected.identity);

        let manifest = run.path().join("workspace/selection.json");
        let original: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&manifest).unwrap()).unwrap();
        assert_eq!(original["version"], 13);
        assert_eq!(original["execution"]["cell_cpu_seconds"], 60);
        let mut tampered = original.clone();
        tampered["execution"]["cell_cpu_seconds"] = serde_json::json!(120);
        std::fs::write(&manifest, serde_json::to_vec(&tampered).unwrap()).unwrap();
        assert!(FrozenWorkspace::reopen(run.path())
            .unwrap_err()
            .to_string()
            .contains("frozen execution policy differs"));
        tampered = original.clone();
        tampered.as_object_mut().unwrap().remove("execution");
        std::fs::write(&manifest, serde_json::to_vec(&tampered).unwrap()).unwrap();
        assert!(FrozenWorkspace::reopen(run.path()).is_err());
        tampered = original;
        tampered["version"] = serde_json::json!(12);
        std::fs::write(&manifest, serde_json::to_vec(&tampered).unwrap()).unwrap();
        let error = FrozenWorkspace::reopen(run.path()).unwrap_err().to_string();
        assert!(error.contains("start a new run"), "{error}");
        assert!(error.contains("matching binary"), "{error}");
    }

    #[test]
    fn pre_capture_selection_requires_explicit_new_run() {
        let project = tempfile::tempdir().unwrap();
        let run = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(project.path().join(".exomonad")).unwrap();
        std::fs::write(
            project.path().join(".exomonad/config.toml"),
            "[defaults]\nmodel = 'gpt-6-sol'\n",
        )
        .unwrap();
        FrozenWorkspace::capture(project.path(), run.path()).unwrap();
        let manifest = run.path().join("workspace/selection.json");
        let mut selection: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&manifest).unwrap()).unwrap();
        selection["version"] = serde_json::json!(1);
        selection
            .as_object_mut()
            .unwrap()
            .remove("runtime_libraries");
        selection.as_object_mut().unwrap().remove("runtime_actors");
        selection
            .as_object_mut()
            .unwrap()
            .remove("runtime_capture_identity");
        selection.as_object_mut().unwrap().remove("core_identity");
        std::fs::write(&manifest, serde_json::to_vec(&selection).unwrap()).unwrap();
        let error = FrozenWorkspace::reopen(run.path()).unwrap_err();
        assert!(error
            .to_string()
            .contains("unsupported frozen workspace format"));
    }

    #[test]
    fn generated_core_identity_must_match_on_host_load() {
        let project = tempfile::tempdir().unwrap();
        let run = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(project.path().join(".exomonad")).unwrap();
        std::fs::write(
            project.path().join(".exomonad/config.toml"),
            "[defaults]\nmodel = 'gpt-6-sol'\n",
        )
        .unwrap();
        FrozenWorkspace::capture(project.path(), run.path()).unwrap();
        let manifest = run.path().join("workspace/selection.json");
        let mut selection: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&manifest).unwrap()).unwrap();
        selection["core_identity"] = serde_json::json!("different-core");
        std::fs::write(&manifest, serde_json::to_vec(&selection).unwrap()).unwrap();
        let error = FrozenWorkspace::reopen(run.path()).unwrap_err();
        assert!(error.to_string().contains("generated Core differs"));
    }

    #[test]
    fn selection_freezes_dependencies_prompts_and_configuration_until_next_run() {
        let project = tempfile::tempdir().unwrap();
        let first = tempfile::tempdir().unwrap();
        let second = tempfile::tempdir().unwrap();
        let authored = project.path().join(".exomonad");
        std::fs::create_dir_all(authored.join("Project")).unwrap();
        std::fs::write(authored.join("config.toml"), "[defaults]\nmodel = 'gpt-6-sol'\n[haskell]\nsource_roots = ['.']\nmodules = ['Project.Work']\n[prompts]\nbase = 'base.md'\napi_guide = 'guide.md'\n").unwrap();
        std::fs::write(
            authored.join("Project/Work.hs"),
            "module Project.Work where\nimport Project.Types\n",
        )
        .unwrap();
        std::fs::write(
            authored.join("Project/Types.hs"),
            "module Project.Types where\ndata Result = Old\n",
        )
        .unwrap();
        std::fs::write(authored.join("base.md"), "Original guidance").unwrap();
        std::fs::write(authored.join("guide.md"), "Original profile guide").unwrap();
        let frozen = FrozenWorkspace::capture(project.path(), first.path()).unwrap();
        let identical_run = tempfile::tempdir().unwrap();
        let identical = FrozenWorkspace::capture(project.path(), identical_run.path()).unwrap();
        assert_eq!(identical.identity, frozen.identity);
        std::fs::write(
            authored.join("Project/Types.hs"),
            "module Project.Types where\ndata Result = New\n",
        )
        .unwrap();
        std::fs::write(authored.join("base.md"), "Revised guidance").unwrap();
        std::fs::write(authored.join("guide.md"), "Revised profile guide").unwrap();
        let reused = FrozenWorkspace::reopen(first.path()).unwrap();
        assert_eq!(reused.prompts, frozen.prompts);
        assert!(
            std::fs::read_to_string(reused.include[0].join("Project/Types.hs"))
                .unwrap()
                .contains("Old")
        );
        let next = FrozenWorkspace::capture(project.path(), second.path()).unwrap();
        assert_ne!(next.identity, frozen.identity);
        assert_eq!(next.prompts["base"], "Revised guidance");
        assert_eq!(frozen.prompts["api-guide"], "Original profile guide");
        assert_eq!(next.prompts["api-guide"], "Revised profile guide");
        assert!(
            std::fs::read_to_string(next.include[0].join("Project/Types.hs"))
                .unwrap()
                .contains("New")
        );
        std::fs::write(frozen.include[0].join("Project/Types.hs"), "tampered").unwrap();
        assert!(FrozenWorkspace::reopen(first.path())
            .unwrap_err()
            .to_string()
            .contains("frozen workspace input changed"));
    }

    #[test]
    fn canonical_workspace_contrib_sources_are_captured() {
        let project = tempfile::tempdir().unwrap();
        let run = tempfile::tempdir().unwrap();
        let authored = project.path().join(".exomonad");
        let contrib = authored.join("Exomonad/Contrib");
        std::fs::create_dir_all(&contrib).unwrap();
        std::fs::write(
            authored.join("config.toml"),
            "[defaults]\nmodel = 'gpt-6-sol'\n[haskell]\nsource_roots = ['.']\n",
        )
        .unwrap();
        let canonical_module = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../.exomonad/workspace/Exomonad/Contrib/Types.hs");
        std::fs::copy(&canonical_module, contrib.join("Types.hs")).unwrap();

        let selected = FrozenWorkspace::capture(project.path(), run.path()).unwrap();

        let captured = selected.include[0].join("Exomonad/Contrib/Types.hs");
        assert_eq!(
            std::fs::read(captured).unwrap(),
            std::fs::read(canonical_module).unwrap()
        );
    }

    #[test]
    fn generated_workspace_module_path_is_reserved_for_each_source_suffix() {
        for module in ["Workspace", "Models"] {
            for suffix in ["hs", "lhs", "hs-boot", "lhs-boot"] {
                let project = tempfile::tempdir().unwrap();
                let run = tempfile::tempdir().unwrap();
                let authored = project.path().join(".exomonad");
                let collision = authored.join(format!("Exomonad/{module}.{suffix}"));
                std::fs::create_dir_all(collision.parent().unwrap()).unwrap();
                std::fs::write(&collision, "").unwrap();
                std::fs::write(
                    authored.join("config.toml"),
                    "[defaults]\nmodel = 'gpt-6-sol'\n[haskell]\nsource_roots = ['.']\n",
                )
                .unwrap();
                let error = FrozenWorkspace::capture(project.path(), run.path())
                    .unwrap_err()
                    .to_string();
                assert!(
                    error.contains("reserved for generated interfaces"),
                    "{module}.{suffix}: {error}"
                );
                assert!(!run.path().join("workspace/selection.json").exists());
            }
        }
    }

    fn catalog_project() -> tempfile::TempDir {
        let mut config: super::super::ExomonadConfig = toml::from_str(include_str!(
            "../../../examples/persona/.exomonad/config.argon.toml"
        ))
        .unwrap();
        config.haskell = HaskellConfig {
            source_roots: vec![PathBuf::from(".")],
            ..Default::default()
        };
        config.prompts = PromptConfig::default();
        {
            let project = tempfile::tempdir().unwrap();
            std::fs::create_dir(project.path().join(".exomonad")).unwrap();
            std::fs::write(
                project.path().join(".exomonad/config.toml"),
                toml::to_string(&config).unwrap(),
            )
            .unwrap();
            project
        }
    }

    #[test]
    fn capture_retry_isolates_generated_modules_left_before_selection_publication() {
        let project = catalog_project();
        let run = tempfile::tempdir().unwrap();
        let first = FrozenWorkspace::capture(project.path(), run.path()).unwrap();
        let abandoned_models = first.workspace_resources().join("Exomonad/Models.hs");
        assert!(abandoned_models.is_file());
        // Reproduce the durable filesystem prefix of an interruption after
        // generated modules were written but before selection publication.
        // No active source or actor has been admitted for this capture.
        std::fs::remove_file(run.path().join("workspace/selection.json")).unwrap();
        std::fs::write(
            project.path().join(".exomonad/config.toml"),
            "[defaults]\nmodel = 'gpt-6-sol'\n[haskell]\nsource_roots = ['.']\n",
        )
        .unwrap();
        let retried = FrozenWorkspace::capture(project.path(), run.path()).unwrap();
        assert!(retried.model_catalog.is_none());
        assert_ne!(retried.workspace_resources(), first.workspace_resources());
        assert_ne!(
            retried.runtime_orchestration(),
            first.runtime_orchestration()
        );
        assert!(
            abandoned_models.is_file(),
            "retry retains the interrupted attempt's evidence"
        );
        assert!(retried.include.iter().all(|root| !root.join("Exomonad/Models.hs").exists()),
            "the actual selected include roots must not expose the abandoned generated model module");
        super::super::source::SourceLayer::new(run.path())
            .ensure_active(&retried)
            .unwrap();
        assert_eq!(
            FrozenWorkspace::reopen(run.path()).unwrap().identity(),
            retried.identity()
        );
    }

    #[test]
    fn frozen_model_catalog_and_generated_bytes_survive_reopen_and_launch_edits() {
        let project = catalog_project();
        let run = tempfile::tempdir().unwrap();
        let selected = FrozenWorkspace::capture(project.path(), run.path()).unwrap();
        let catalog = selected.model_catalog.as_ref().unwrap();
        let generated = selected.workspace_resources().join("Exomonad/Models.hs");
        let bytes = std::fs::read(&generated).unwrap();
        assert_eq!(bytes, catalog.render_haskell_models().unwrap().as_bytes());
        assert_eq!(
            selected.files[generated
                .strip_prefix(run.path().join("workspace"))
                .unwrap()],
            blake3::hash(&bytes).to_hex().to_string()
        );
        assert_eq!(catalog.primary, "argon");
        let reopened = FrozenWorkspace::reopen(run.path()).unwrap();
        assert_eq!(
            serde_json::to_value(&reopened.model_catalog).unwrap(),
            serde_json::to_value(&selected.model_catalog).unwrap()
        );
        assert_eq!(
            std::fs::read(reopened.workspace_resources().join("Exomonad/Models.hs")).unwrap(),
            bytes
        );

        let mut edited = selected.config().unwrap();
        edited
            .inference
            .as_mut()
            .unwrap()
            .profiles
            .get_mut("argon")
            .unwrap()
            .default = "flash".into();
        std::fs::write(
            project.path().join(".exomonad/config.toml"),
            toml::to_string(&edited).unwrap(),
        )
        .unwrap();
        let retained = FrozenWorkspace::reopen(run.path()).unwrap();
        assert_eq!(
            retained.config().unwrap().defaults.model,
            exomonad_actor::Model::GeminiArgon
        );
        assert_eq!(
            serde_json::to_value(&retained.model_catalog).unwrap(),
            serde_json::to_value(&selected.model_catalog).unwrap()
        );
        assert_eq!(std::fs::read(&generated).unwrap(), bytes);

        let next_run = tempfile::tempdir().unwrap();
        let next = FrozenWorkspace::capture(project.path(), next_run.path()).unwrap();
        let next_catalog = next.model_catalog.as_ref().unwrap();
        assert_eq!(next_catalog.primary, "flash");
        assert_ne!(next_catalog.identity, catalog.identity);
        assert_ne!(
            std::fs::read(next.workspace_resources().join("Exomonad/Models.hs")).unwrap(),
            bytes
        );
    }

    #[test]
    fn frozen_model_catalog_tampering_refuses_before_reopen() {
        let project = catalog_project();
        let run = tempfile::tempdir().unwrap();
        FrozenWorkspace::capture(project.path(), run.path()).unwrap();
        let manifest = run.path().join("workspace/selection.json");
        let original: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&manifest).unwrap()).unwrap();
        for pointer in [
            "/model_catalog/identity",
            "/model_catalog/primary",
            "/model_catalog/models/argon/provider",
        ] {
            let mut tampered = original.clone();
            *tampered.pointer_mut(pointer).unwrap() = serde_json::json!("tampered");
            std::fs::write(&manifest, serde_json::to_vec(&tampered).unwrap()).unwrap();
            let error = FrozenWorkspace::reopen(run.path()).unwrap_err().to_string();
            assert!(
                error.contains("frozen model catalog differs from captured launch configuration"),
                "{pointer}: {error}"
            );
        }
        std::fs::write(&manifest, serde_json::to_vec(&original).unwrap()).unwrap();
        assert!(FrozenWorkspace::reopen(run.path()).is_ok());
    }

    #[test]
    fn generated_model_bytes_and_added_authored_shadow_fail_input_admission() {
        let project = catalog_project();
        let run = tempfile::tempdir().unwrap();
        let selected = FrozenWorkspace::capture(project.path(), run.path()).unwrap();
        let generated = selected.workspace_resources().join("Exomonad/Models.hs");
        let original = std::fs::read(&generated).unwrap();
        std::fs::write(&generated, "module Exomonad.Models where\n").unwrap();
        let error = FrozenWorkspace::reopen(run.path()).unwrap_err().to_string();
        assert!(
            error.contains(&format!(
                "frozen workspace input changed: {}",
                generated
                    .strip_prefix(run.path().join("workspace"))
                    .unwrap()
                    .display()
            )),
            "{error}"
        );
        std::fs::write(&generated, original).unwrap();
        assert!(FrozenWorkspace::reopen(run.path()).is_ok());

        let shadow = project.path().join(".exomonad/Exomonad/Models.hs");
        std::fs::create_dir_all(shadow.parent().unwrap()).unwrap();
        std::fs::write(shadow, "module Exomonad.Models where\n").unwrap();
        // Reopening keeps the captured source, including after an authored shadow appears.
        let retained = FrozenWorkspace::reopen(run.path()).unwrap();
        assert_eq!(
            std::fs::read(retained.workspace_resources().join("Exomonad/Models.hs")).unwrap(),
            selected
                .model_catalog
                .as_ref()
                .unwrap()
                .render_haskell_models()
                .unwrap()
                .as_bytes()
        );
    }

    #[test]
    fn invalid_import_or_missing_source_fails_before_launch() {
        let project = tempfile::tempdir().unwrap();
        std::fs::create_dir(project.path().join(".exomonad")).unwrap();
        for module in ["Project.Work\nimport Bad", "Project.Missing"] {
            let run = tempfile::tempdir().unwrap();
            std::fs::write(
                project.path().join(".exomonad/config.toml"),
                format!(
                    "[defaults]\nmodel = 'gpt-6-sol'\n[haskell]\nmodules = [{}]\n",
                    serde_json::to_string(module).unwrap()
                ),
            )
            .unwrap();
            assert!(FrozenWorkspace::capture(project.path(), run.path()).is_err());
        }
    }

    #[test]
    fn spec_selection_is_qualified_and_frozen_with_the_package() {
        let project = tempfile::tempdir().unwrap();
        let authored = project.path().join(".exomonad");
        std::fs::create_dir(&authored).unwrap();
        let write = |entry: &str| {
            std::fs::write(
                authored.join("config.toml"),
                format!(
                    "[defaults]\nmodel='gpt-6-sol'\n[haskell]\nspec={}\n",
                    serde_json::to_string(entry).unwrap(),
                ),
            )
            .unwrap()
        };
        for entry in [
            "agentSpec",
            "Project.Spec.agentSpec\nimport Bad",
            "Project.Spec.AgentSpec",
            "Project.Spec.agentSpec ()",
        ] {
            write(entry);
            assert!(
                FrozenWorkspace::capture(project.path(), tempfile::tempdir().unwrap().path())
                    .is_err()
            );
        }
        write("Project.Spec.agentSpec");
        let run = tempfile::tempdir().unwrap();
        let frozen = FrozenWorkspace::capture(project.path(), run.path()).unwrap();
        assert_eq!(frozen.spec.as_deref(), Some("Project.Spec.agentSpec"));
        write("Project.Next.agentSpec");
        let same_run = FrozenWorkspace::reopen(run.path()).unwrap();
        assert_eq!(same_run.spec, frozen.spec);
        let next =
            FrozenWorkspace::capture(project.path(), tempfile::tempdir().unwrap().path()).unwrap();
        assert_eq!(next.spec.as_deref(), Some("Project.Next.agentSpec"));
        assert_ne!(next.identity, frozen.identity);
    }

    /// External Haskell source pinned through the project's flake reaches a
    /// run the same way authored source does: captured into the frozen
    /// workspace, importable by module name, and covered by the compile
    /// cache's own content fingerprint. A local override stands in for the pin
    /// without rewriting `flake.lock`, and editing that override moves the
    /// cache key — which is what makes the rapid-development loop honest.
    #[test]
    fn flake_pinned_sources_are_captured_overridden_and_rekeyed() {
        let project = tempfile::tempdir().unwrap();
        let pinned = tempfile::tempdir().unwrap();
        let authored = project.path().join(".exomonad");
        std::fs::create_dir_all(&authored).unwrap();
        let local = authored.join("local-ext");
        write_tiny_module(pinned.path(), "41");
        write_tiny_module(&local, "99");
        pin_tiny_input(project.path(), pinned.path());
        let config = |overridden: bool| {
            let mut text = String::from(
                "[defaults]\nmodel = 'gpt-6-sol'\n[haskell]\nmodules = ['Ext.Tiny']\n[haskell.flake_sources]\ntiny = ['src']\n",
            );
            if overridden {
                text.push_str("[haskell.flake_overrides]\ntiny = 'local-ext'\n");
            }
            std::fs::write(authored.join("config.toml"), text).unwrap();
        };
        let tiny = |frozen: &FrozenWorkspace| {
            let root = frozen
                .include
                .iter()
                .find(|root| root.join("Ext/Tiny.hs").is_file())
                .expect("the pinned module is captured as an ordinary source root");
            std::fs::read_to_string(root.join("Ext/Tiny.hs")).unwrap()
        };

        config(false);
        let first_run = tempfile::tempdir().unwrap();
        let first = FrozenWorkspace::capture(project.path(), first_run.path()).unwrap();
        assert!(tiny(&first).contains("41"), "{}", tiny(&first));
        let lock = std::fs::read(project.path().join("flake.lock")).unwrap();

        config(true);
        let second_run = tempfile::tempdir().unwrap();
        let second = FrozenWorkspace::capture(project.path(), second_run.path()).unwrap();
        assert!(tiny(&second).contains("99"), "{}", tiny(&second));
        assert_eq!(
            std::fs::read(project.path().join("flake.lock")).unwrap(),
            lock,
            "an override is a working change, not a re-pin"
        );
        assert_ne!(first.identity, second.identity);
        assert_ne!(cache_key(&first.include), cache_key(&second.include));

        write_tiny_module(&local, "123");
        let third_run = tempfile::tempdir().unwrap();
        let third = FrozenWorkspace::capture(project.path(), third_run.path()).unwrap();
        assert!(tiny(&third).contains("123"), "{}", tiny(&third));
        assert_ne!(cache_key(&second.include), cache_key(&third.include));
    }

    #[test]
    fn unavailable_flake_input_refuses_offline_source_admission() {
        assert!(
            std::env::var_os(exomonad_workspace::ENV_NIX_OFFLINE).is_some(),
            "native source admission must explicitly refuse network fetching"
        );
        assert!(
            nix_bin().is_file(),
            "source admission requires its declared Nix executable"
        );
        let project = tempfile::tempdir().unwrap();
        let missing = project.path().join("unavailable-pinned-input");
        pin_tiny_input(project.path(), &missing);
        let config = HaskellConfig {
            flake_sources: BTreeMap::from([("tiny".to_owned(), vec![PathBuf::from("src")])]),
            ..HaskellConfig::default()
        };
        let error = resolve_source_roots(project.path(), &config)
            .expect_err("missing pinned source must refuse")
            .to_string();
        assert!(
            error.contains("cannot fetch the project's flake inputs"),
            "{error}"
        );
        assert!(error.contains("unavailable-pinned-input"), "{error}");
        assert!(!project.path().join("flake.lock").exists());
    }

    /// The pinned module is not merely captured. The resident machine compiles
    /// it into the swarm's own program, every actor reaches it through the same
    /// include list, and a prepared cell evaluates a value that only the
    /// external source can supply.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_flake_pinned_module_answers_a_prepared_cell() {
        let project = tempfile::tempdir().unwrap();
        let pinned = tempfile::tempdir().unwrap();
        let authored = project.path().join(".exomonad/Project");
        std::fs::create_dir_all(&authored).unwrap();
        write_tiny_module(pinned.path(), "41");
        std::fs::write(
            project.path().join(".exomonad/config.toml"),
            "[defaults]\nmodel = 'gpt-6-sol'\n[haskell]\nsource_roots = ['.']\nmodules = ['Ext.Tiny']\nchecks = ['Project.Checks.pinned']\n[haskell.flake_sources]\ntiny = ['src']\n",
        )
        .unwrap();
        std::fs::write(
            authored.join("Checks.hs"),
            &tidepool_testing::fixture_source(
                "exomonad/host/src/exomonad/workspace_pinned_check.hs",
            ),
        )
        .unwrap();
        pin_tiny_input(project.path(), pinned.path());
        crate::exomonad::check(Some(project.path().to_path_buf()), true)
            .await
            .unwrap();
    }

    fn write_tiny_module(root: &Path, value: &str) {
        std::fs::create_dir_all(root.join("src/Ext")).unwrap();
        std::fs::write(
            root.join("src/Ext/Tiny.hs"),
            format!("module Ext.Tiny where\n\ntiny :: Int\ntiny = {value}\n"),
        )
        .unwrap();
    }

    /// Declare `tiny` as a non-flake source input of the project's own flake.
    /// Nix resolves a project directory through its enclosing Git tree, which
    /// every Exomonad workspace has, and reads only files Git knows about.
    fn pin_tiny_input(project: &Path, pinned: &Path) {
        std::fs::write(
            project.join("flake.nix"),
            format!(
                "{{\n  inputs.tiny = {{ url = \"path:{}\"; flake = false; }};\n  outputs = _: {{ }};\n}}\n",
                pinned.display()
            ),
        )
        .unwrap();
        for argv in [&["init", "-q"][..], &["add", "-A"][..]] {
            assert!(std::process::Command::new("git")
                .args(argv)
                .current_dir(project)
                .status()
                .unwrap()
                .success());
        }
    }

    /// Source-revision identity; artifact reuse additionally validates the
    /// compiler's consumed dependency and import-resolution evidence.
    fn cache_key(include: &[PathBuf]) -> String {
        tidepool_toolchain::cache::source_roots_identity(b"source-revision-test", include).unwrap()
    }

    #[test]
    fn workspace_program_validation_uses_frozen_sources_and_rejects_bad_revisions() {
        let project = tempfile::tempdir().unwrap();
        let old_run = tempfile::tempdir().unwrap();
        let new_run = tempfile::tempdir().unwrap();
        let authored = project.path().join(".exomonad");
        std::fs::create_dir_all(authored.join("Project")).unwrap();
        std::fs::write(
            authored.join("config.toml"),
            "[defaults]\nmodel = 'gpt-6-sol'\n[haskell]\nsource_roots = ['.']\nmodules = ['Project.Check']\n",
        )
        .unwrap();
        let source = authored.join("Project/Check.hs");
        std::fs::write(
            &source,
            "module Project.Check where\ncheck :: Bool\ncheck = True\n",
        )
        .unwrap();
        let old = FrozenWorkspace::capture(project.path(), old_run.path()).unwrap();
        std::fs::write(
            &source,
            "module Project.Check where\ncheck :: Bool\ncheck = undefinedWorkspaceFunction\n",
        )
        .unwrap();
        tidepool_testing::with_settlement(|settlement| {
            crate::actor_host::validate_workspace_program(&old, old_run.path(), settlement)
        })
        .unwrap();
        let new = FrozenWorkspace::capture(project.path(), new_run.path()).unwrap();
        let error = tidepool_testing::with_settlement(|settlement| {
            crate::actor_host::validate_workspace_program(&new, new_run.path(), settlement)
        })
        .unwrap_err();
        assert!(
            error.to_string().contains("undefinedWorkspaceFunction"),
            "{error}"
        );
    }
}

#[cfg(test)]
mod source_capture_tests;
