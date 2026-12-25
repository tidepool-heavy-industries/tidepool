//! Authored Exomonad project inputs. The host owns publication and reopening of
//! the frozen selection, runtime libraries and generated modules.

mod capture;
mod roots;

pub use capture::{
    capture_sources, copy_authored, inspect_sources, read_captured_source_files,
    CapturedSourceReadBudget, CapturedSourceReadError, SourceReadObserver,
};
pub use roots::{nix_bin, nix_command, resolve_source_roots, ENV_NIX_OFFLINE};

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

#[derive(Clone, Debug, Default, Serialize)]
pub struct HaskellConfig {
    pub source_roots: Vec<PathBuf>,
    /// Haskell source directories inside the project's flake inputs, keyed by
    /// the input name `flake.nix` declares. Each directory is relative to the
    /// root of the fetched input.
    pub flake_sources: BTreeMap<String, Vec<PathBuf>>,
    /// Directories that stand in for a pinned input while it is being
    /// developed. Relative to `.exomonad`, like every other configured path; an
    /// absolute path reaches a sibling checkout directly.
    pub flake_overrides: BTreeMap<String, PathBuf>,
    pub modules: Vec<String>,
    pub checks: Vec<String>,
    /// The workspace's agent spec, for a workspace that wants a name other
    /// than the `AgentSpec.agentSpec` an actor's own checkout supplies. Rule
    /// two of spec discovery.
    pub spec: Option<String>,
}

impl<'de> Deserialize<'de> for HaskellConfig {
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<Self, D::Error> {
        #[derive(Default, Deserialize)]
        #[serde(default, deny_unknown_fields)]
        struct Fields {
            source_roots: Vec<PathBuf>,
            flake_sources: BTreeMap<String, Vec<PathBuf>>,
            flake_overrides: BTreeMap<String, PathBuf>,
            modules: Vec<String>,
            checks: Vec<String>,
            spec: Option<String>,
            tools: Option<serde::de::IgnoredAny>,
        }
        let fields = Fields::deserialize(deserializer)?;
        if fields.tools.is_some() {
            return Err(serde::de::Error::custom(
                "[haskell] tools is obsolete; replace it with spec = 'Module.agentSpec' and define agentSpec = defaultSpec { specTools = yourTools } in that module",
            ));
        }
        Ok(Self {
            source_roots: fields.source_roots,
            flake_sources: fields.flake_sources,
            flake_overrides: fields.flake_overrides,
            modules: fields.modules,
            checks: fields.checks,
            spec: fields.spec,
        })
    }
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct PromptConfig {
    pub base: Option<PathBuf>,
    pub agent: Option<PathBuf>,
    pub api_guide: Option<PathBuf>,
    pub files: BTreeMap<String, PathBuf>,
}

impl HaskellConfig {
    /// Check configured names against the captured trees before adding generated roots.
    pub fn validate_captured(&self, include: &[PathBuf]) -> Result<()> {
        for entry in self.checks.iter().chain(&self.spec) {
            entry_module(entry)?;
        }
        for module in &self.modules {
            if !valid_module(module) {
                return Err(format!("invalid configured Haskell module: {module:?}").into());
            }
            if !provides_module(include, module) {
                return Err(format!(
                    "configured module {module} is missing from captured source roots"
                )
                .into());
            }
        }
        if include.iter().any(|root| generates_workspace_module(root)) {
            return Err(
                "Exomonad.Workspace and Exomonad.Models are reserved for generated interfaces"
                    .into(),
            );
        }
        Ok(())
    }
}

pub fn provides_module(roots: &[PathBuf], module: &str) -> bool {
    let relative = module.replace('.', "/");
    roots.iter().any(|root| {
        root.join(format!("{relative}.hs")).is_file()
            || root.join(format!("{relative}.lhs")).is_file()
    })
}

impl PromptConfig {
    pub fn read(self, workspace: &Path) -> Result<BTreeMap<String, String>> {
        let base = workspace.join(".exomonad");
        let mut prompts = BTreeMap::new();
        for (name, path) in [
            ("base", self.base),
            ("agent", self.agent),
            ("api-guide", self.api_guide),
        ] {
            if let Some(path) = path {
                let text = std::fs::read_to_string(base.join(path))?;
                if text.trim().is_empty() {
                    return Err(format!("configured {name} prompt is empty").into());
                }
                prompts.insert(name.to_owned(), text);
            }
        }
        for (name, path) in self.files {
            if name.trim().is_empty() || matches!(name.as_str(), "base" | "agent" | "api-guide") {
                return Err(format!("project prompt name is empty or reserved: {name:?}").into());
            }
            let text = std::fs::read_to_string(base.join(path))?;
            if text.trim().is_empty() {
                return Err(format!("configured project prompt {name:?} is empty").into());
            }
            prompts.insert(name, text);
        }
        Ok(prompts)
    }
}

fn generates_workspace_module(root: &Path) -> bool {
    ["hs", "lhs", "hs-boot", "lhs-boot"]
        .into_iter()
        .any(|suffix| {
            ["Workspace", "Models"]
                .iter()
                .any(|name| root.join(format!("Exomonad/{name}.{suffix}")).is_file())
        })
}

/// The project-relative path of the authored workspace directory: the last
/// configured `[haskell] source_roots` entry, resolved against `.exomonad`.
///
/// A project names its own package directly as `source_roots = ["."]`, or
/// layers a checked-out workspace after a shared root as
/// `source_roots = [".", "workspace"]` (the submodule layout `exomonad new`
/// writes via `add_default_workspace`). Either way the last entry is the
/// checkout that actually carries `Project/*.hs` and the `checks/` fixtures
/// recipes read; earlier entries, when present, contribute only shared files
/// like `AgentSpec.hs`. One resolver, reused by every recipe site that builds
/// a fixture path instead of each hardcoding where the workspace lives.
pub fn authored_workspace_root(source_roots: &[PathBuf]) -> String {
    let last = source_roots
        .last()
        .map(PathBuf::as_path)
        .unwrap_or_else(|| Path::new("."));
    let joined: PathBuf = Path::new(".exomonad")
        .join(last)
        .components()
        .filter(|component| !matches!(component, std::path::Component::CurDir))
        .collect();
    joined.to_string_lossy().replace('\\', "/")
}

/// Select the first exact match or all configured checks in declaration order.
pub fn select_checks<'a>(
    checks: &'a [String],
    recipe: Option<&str>,
) -> std::result::Result<Vec<&'a String>, String> {
    match recipe {
        None => Ok(checks.iter().collect()),
        Some(requested) => match checks.iter().find(|entry| entry.as_str() == requested) {
            Some(entry) => Ok(vec![entry]),
            None => Err(format!(
                "recipe {requested:?} is not configured; choose one of: {}",
                checks.join(", ")
            )),
        },
    }
}

pub fn entry_module(entry: &str) -> Result<&str> {
    let Some((module, function)) = entry.rsplit_once('.') else {
        return Err(format!("Haskell entry must be Module.function: {entry}").into());
    };
    if !valid_module(module)
        || !function.starts_with(|c: char| c.is_ascii_lowercase())
        || !function
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '\'')
    {
        return Err(format!("invalid Haskell entry: {entry}").into());
    }
    Ok(module)
}

fn valid_module(module: &str) -> bool {
    !module.is_empty()
        && module.split('.').all(|part| {
            let mut chars = part.chars();
            chars.next().is_some_and(|c| c.is_ascii_uppercase())
                && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '\'')
        })
}

#[test]
fn recipe_selector_matches_one_configured_entry_exactly() {
    let checks = vec![
        "Project.Checks.workbench".to_owned(),
        "Project.JevChecks.reflex".to_owned(),
    ];

    assert_eq!(
        select_checks(&checks, Some("Project.JevChecks.reflex")).unwrap(),
        vec![&checks[1]]
    );
    assert_eq!(
        select_checks(&checks, None).unwrap(),
        vec![&checks[0], &checks[1]]
    );
}

#[test]
fn recipe_selector_rejects_unconfigured_entries() {
    let checks = vec!["Project.Checks.workbench".to_owned()];
    let error = select_checks(&checks, Some("Project.Checks.missing")).unwrap_err();
    assert_eq!(
        error,
        r#"recipe "Project.Checks.missing" is not configured; choose one of: Project.Checks.workbench"#,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn obsolete_tools_key_explains_the_spec_migration() {
        for tools in ["'Project.Tools.tools'", "17", "[]"] {
            let config = format!("tools = {tools}\nspec = 'Project.Spec.agentSpec'\n");
            let error = toml::from_str::<HaskellConfig>(&config)
                .unwrap_err()
                .to_string();
            assert!(error.contains("[haskell] tools is obsolete"), "{error}");
            assert!(error.contains("specTools = yourTools"), "{error}");
        }
    }

    #[test]
    fn captured_modules_and_qualified_entries_share_the_module_grammar() {
        let project = tempfile::tempdir().unwrap();
        let source = project.path().join(".exomonad/src/Project");
        std::fs::create_dir_all(&source).unwrap();
        std::fs::write(source.join("Spec.lhs"), "module Project.Spec where").unwrap();
        let mut config: HaskellConfig = toml::from_str(
            r#"
            source_roots = ["src"]
            modules = ["Project.Spec"]
            checks = ["Project.Spec.check_2'"]
            spec = "Project.Spec.agentSpec"
            "#,
        )
        .unwrap();
        let roots = resolve_source_roots(project.path(), &config).unwrap();
        config.validate_captured(&roots).unwrap();
        assert_eq!(entry_module(&config.checks[0]).unwrap(), "Project.Spec");
        for entry in [
            "check",
            "Project..Spec.check",
            "project.Spec.check",
            "Project.Spec.Check",
            "Project.Spec.check\nimport Bad",
        ] {
            let mut invalid = config.clone();
            invalid.spec = Some(entry.into());
            assert!(invalid.validate_captured(&roots).is_err(), "{entry:?}");
            invalid.spec = None;
            invalid.checks = vec![entry.into()];
            assert!(invalid.validate_captured(&roots).is_err(), "{entry:?}");
        }
        config.modules = vec!["Project.Missing".into()];
        assert!(config.validate_captured(&roots).is_err());
    }

    #[test]
    fn project_prompt_names_cannot_replace_configured_roles() {
        let project = tempfile::tempdir().unwrap();
        let base = project.path().join(".exomonad");
        std::fs::create_dir(&base).unwrap();
        std::fs::write(base.join("base.md"), "Base\n").unwrap();
        std::fs::write(base.join("intro.md"), "Intro\n").unwrap();
        let config = PromptConfig {
            base: Some("base.md".into()),
            files: BTreeMap::from([("intro".to_owned(), "intro.md".into())]),
            ..Default::default()
        };
        let prompts = config.clone().read(project.path()).unwrap();
        assert_eq!(prompts["base"], "Base\n");
        assert_eq!(prompts["intro"], "Intro\n");
        for name in ["base", "agent", "api-guide", "  "] {
            let mut invalid = config.clone();
            invalid.files.insert(name.into(), "intro.md".into());
            assert!(invalid.read(project.path()).is_err(), "{name:?}");
        }
        std::fs::write(base.join("intro.md"), " \n").unwrap();
        assert!(config.read(project.path()).is_err());
    }
}
