//! Restore public declaration authority through the existing log and scope owners.

use super::*;
use std::collections::BTreeSet;
use std::sync::Arc;
use tidepool_toolchain::declaration_join::{
    certify_recovered_declaration_tip_in_context, ClassInstanceEvidence, DeclarationExport,
    DeclarationKind, ExportIdentity, ExportNamespace, InstanceInventory,
    RecoveredArtifactAcquisition, RecoveryDeclarationOrigin, RecoveryDeclarationSelection,
};

/// Configured native composition backed by the lifetime run lock. This trait
/// is never a model-facing capability or a serialized recovery descriptor.
pub trait RecoveryRunAuthority: Send + Sync {
    fn owns_run(&self, run_root: &Path) -> std::io::Result<bool>;
}

/// Configured composition of the run lease and an opaque, after-admission
/// actor-journal receipt validated against the live actor placement.
pub trait RecoverySuccessorAuthority: Send + Sync {
    fn validate_successor(
        &self,
        run_root: &Path,
        predecessor: &RecoveryPublicOwner,
        successor: &RecoveryPublicOwner,
        session: SessionId,
        target: ScopeId,
    ) -> std::io::Result<bool>;
}

/// The observed machine domain before attachment created any initial roots.
/// An existing run database may contain only independent child domains.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RecoveredDomainPresence {
    Absent,
    Empty,
    Published,
}

/// Retains the configured host lease and immutable demanded compiler receipts.
/// The database path and the compiler artifact directory are separate facts.
pub(super) struct OwnedRecoveryManifest {
    authority: Arc<dyn RecoveryRunAuthority>,
    root: PathBuf,
    path: PathBuf,
    artifact_root: PathBuf,
    hydration: parking_lot::Mutex<RecoveryHydration>,
}

struct RecoveryHydration {
    contexts:
        BTreeMap<tidepool_toolchain::exact_context::ContextRoot, recovery::ScopedCompilerContext>,
    acquisition: RecoveredArtifactAcquisition,
}

pub(super) fn same_manifest_owner(
    left: &Option<Arc<OwnedRecoveryManifest>>,
    right: &Option<Arc<OwnedRecoveryManifest>>,
) -> bool {
    match (left, right) {
        (None, None) => true,
        (Some(left), Some(right)) => Arc::ptr_eq(left, right),
        _ => false,
    }
}

impl OwnedRecoveryManifest {
    /// This check has no SQL work and is also used before consuming a held
    /// generation lease. The retained host authority can revoke admission.
    pub(super) fn validate_owner(&self) -> Result<(), SessionError> {
        let invalid = |detail: String| SessionError::RecoveryManifest {
            path: self.path.clone(),
            detail,
        };
        if !self
            .authority
            .owns_run(&self.root)
            .map_err(|error| invalid(error.to_string()))?
            || self
                .root
                .canonicalize()
                .map_err(|error| invalid(error.to_string()))?
                != self.root
            || self
                .path
                .canonicalize()
                .map_err(|error| invalid(error.to_string()))?
                != self.path
            || self.path.parent() != Some(self.root.as_path())
            || self
                .artifact_root
                .canonicalize()
                .map_err(|error| invalid(error.to_string()))?
                != self.artifact_root
            || !self.artifact_root.starts_with(&self.root)
        {
            return Err(invalid(
                "configured recovery owner no longer owns these canonical run paths".into(),
            ));
        }
        Ok(())
    }
}

/// Acquire only newly demanded immutable payloads, then authenticate each exact
/// demanded context through the compiler inventory owner. Historical roots
/// outside this set do not cause artifact reads or compiler reconstruction.
fn hydrate_context_roots(
    graph: &recovery::RecoveryGraph,
    owner: &OwnedRecoveryManifest,
    roots: &BTreeSet<tidepool_toolchain::exact_context::ContextRoot>,
) -> Result<(), SessionError> {
    owner.validate_owner()?;
    graph
        .store()
        .ensure_ready()
        .map_err(|error| SessionError::RecoveryStore(Box::new(error)))?;
    let cached = owner.hydration.lock();
    let demanded = roots
        .iter()
        .filter(|root| !cached.contexts.contains_key(*root))
        .cloned()
        .collect::<Vec<_>>();
    drop(cached);
    if demanded.is_empty() {
        return Ok(());
    }
    let mut receipts = Vec::new();
    let mut bindings = BTreeSet::new();
    let mut edges = BTreeSet::new();
    let mut package_products = BTreeSet::new();
    let acquired = graph
        .acquire_contexts(&demanded)
        .map_err(|error| recovery::graph_error(&owner.path, error))?;
    for (root, receipt) in demanded.into_iter().zip(acquired) {
        let snapshot = receipt.snapshot();
        package_products.extend(snapshot.native_package_artifacts_introduced(None));
        let selection = snapshot
            .graph_selection()
            .map_err(|error| SessionError::RecoverySnapshot(Box::new(error)))?;
        bindings.extend(selection.bindings.iter().copied());
        edges.extend(
            snapshot
                .binding_dependencies()
                .map_err(|error| SessionError::RecoverySnapshot(Box::new(error)))?,
        );
        receipts.push((root, receipt));
    }
    let mut artifacts = bindings
        .iter()
        .map(|binding| binding.artifact)
        .collect::<BTreeSet<_>>();
    artifacts.extend(package_products);
    let mut references = Vec::new();
    let mut descriptors = Vec::new();
    for id in artifacts {
        let artifact = graph
            .artifact(id)
            .map_err(|error| recovery::graph_error(&owner.path, error))?
            .ok_or(SessionError::WrongPublicManifestTicket)?;
        descriptors.push(artifact.descriptor());
        references.push(artifact.payload_reference());
    }
    let mut stage = owner
        .hydration
        .lock()
        .acquisition
        .stage_payloads(&references)
        .map_err(|error| SessionError::RecoveryArtifacts(Box::new(error)))?;
    let inventory = stage
        .capture_payloads_bound(
            &references,
            &descriptors,
            &bindings.into_iter().collect::<Vec<_>>(),
            &edges.into_iter().collect::<Vec<_>>(),
        )
        .map_err(|error| SessionError::RecoveryArtifacts(Box::new(error)))?;
    let contexts = graph.recover_compiler_contexts(&inventory, &receipts)?;
    let restored = receipts
        .into_iter()
        .zip(contexts)
        .map(|((root, _), context)| (root, context))
        .collect::<Vec<_>>();
    owner.validate_owner()?;
    graph
        .store()
        .ensure_ready()
        .map_err(|error| SessionError::RecoveryStore(Box::new(error)))?;
    let mut held = owner.hydration.lock();
    held.acquisition
        .append(stage)
        .map_err(|error| SessionError::RecoveryArtifacts(Box::new(error)))?;
    for (root, context) in restored {
        held.contexts.entry(root).or_insert(context);
    }
    Ok(())
}

fn cached_context(
    owner: &OwnedRecoveryManifest,
    root: &tidepool_toolchain::exact_context::ContextRoot,
) -> Result<recovery::ScopedCompilerContext, SessionError> {
    owner
        .hydration
        .lock()
        .contexts
        .get(root)
        .cloned()
        .ok_or(SessionError::WrongPublicManifestTicket)
}

impl SessionLib {
    pub fn recovered_domain_presence(&self) -> Result<RecoveredDomainPresence, SessionError> {
        let state = self
            .durable_graph
            .as_ref()
            .ok_or(SessionError::WrongPublicManifestTicket)?;
        state
            .store
            .ensure_ready()
            .map_err(|error| SessionError::RecoveryStore(Box::new(error)))?;
        state
            .owner
            .as_ref()
            .ok_or(SessionError::WrongPublicManifestTicket)?
            .validate_owner()?;
        Ok(
            if state.attach_origin == recovery::DomainAttachOrigin::Created {
                RecoveredDomainPresence::Absent
            } else if state
                .store
                .has_public_owners(state.domain_id)
                .map_err(|error| SessionError::RecoveryStore(Box::new(error)))?
            {
                RecoveredDomainPresence::Published
            } else {
                RecoveredDomainPresence::Empty
            },
        )
    }

    pub fn has_recovered_domain(&self) -> Result<bool, SessionError> {
        Ok(self.recovered_domain_presence()? != RecoveredDomainPresence::Absent)
    }

    /// Observe the exact domain revision and keyed public owner without
    /// minting a scope, transferring ownership, or expanding context roots.
    pub fn validate_recovered_public_owner(
        &self,
        expected: &RecoveryPublicOwner,
    ) -> Result<bool, SessionError> {
        let state = self
            .durable_graph
            .as_ref()
            .ok_or(SessionError::WrongPublicManifestTicket)?;
        let retained = state
            .owner
            .as_ref()
            .ok_or(SessionError::WrongPublicManifestTicket)?;
        retained.validate_owner()?;
        let snapshot = state
            .store
            .read_snapshot_identity(state.domain_id, Some(expected))
            .map_err(|error| SessionError::RecoveryStore(Box::new(error)))?
            .ok_or(SessionError::WrongPublicManifestTicket)?;
        if snapshot.domain.revision != state.store_revision
            || snapshot.domain.content_revision != state.graph.content_revision()
            || snapshot.domain.allocation_ceiling != state.allocation_ceiling
            || snapshot.domain.lineage != state.graph.lineage()
            || Some(&snapshot.domain.snapshot_root) != state.graph.domain_root()
        {
            return Err(SessionError::WrongPublicManifestTicket);
        }
        let Some(current) = snapshot.public_owner else {
            return Ok(false);
        };
        let matches = state.graph.public_owner_state(expected) == Some(&current);
        retained.validate_owner()?;
        Ok(matches)
    }

    pub(super) fn recovered_public_compiler_context(
        &self,
        public_owner: &RecoveryPublicOwner,
    ) -> Result<Option<recovery::ScopedCompilerContext>, SessionError> {
        if !self.validate_recovered_public_owner(public_owner)? {
            return Err(SessionError::WrongPublicManifestTicket);
        }
        let state = self
            .durable_graph
            .as_ref()
            .ok_or(SessionError::WrongPublicManifestTicket)?;
        let surface = state
            .graph
            .surface(public_owner)
            .map_err(|error| recovery::graph_error(&state.path, error))?
            .ok_or(SessionError::WrongPublicManifestTicket)?;
        let Some(root) = &surface.context_root else {
            return Ok(None);
        };
        let owner = state
            .owner
            .as_ref()
            .ok_or(SessionError::WrongPublicManifestTicket)?;
        hydrate_context_roots(&state.graph, owner, &BTreeSet::from([root.clone()]))?;
        Ok(Some(cached_context(owner, root)?))
    }

    /// Attach one exact machine-session domain under the configured run lease.
    /// Root survives host reincarnation; independent Session domains are issued
    /// once and never reopen another machine's identity.
    pub fn attach_owned_recovery_domain(
        &mut self,
        store: Arc<RunRecoveryStore>,
        domain: RecoveryDomainId,
        artifact_root: PathBuf,
        authority: Arc<dyn RecoveryRunAuthority>,
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
    ) -> Result<(), SessionError> {
        let path = store.path().to_path_buf();
        let invalid = |detail: String| SessionError::RecoveryManifest {
            path: path.clone(),
            detail,
        };
        if self.log.generation() != Generation(0)
            || self.value_generation != Generation(0)
            || self.local_generation_issued
            || self.durable_graph.is_some()
        {
            return Err(invalid(
                "recovery must attach before declaration or value identities are admitted".into(),
            ));
        }
        if let RecoveryDomainId::Session(id) = domain {
            if id != self.id {
                return Err(SessionError::WrongPublicManifestTicket);
            }
        }
        let root = path
            .parent()
            .ok_or_else(|| invalid("recovery store has no host run directory".into()))?
            .canonicalize()
            .map_err(|error| invalid(error.to_string()))?;
        if path
            .canonicalize()
            .map_err(|error| invalid(error.to_string()))?
            != path
            || artifact_root
                .canonicalize()
                .map_err(|error| invalid(error.to_string()))?
                != artifact_root
            || self
                .root
                .canonicalize()
                .map_err(|error| invalid(error.to_string()))?
                != artifact_root
        {
            return Err(invalid(
                "recovery attachment requires its actual canonical store and compiler directory"
                    .into(),
            ));
        }
        let owner = Arc::new(OwnedRecoveryManifest {
            authority,
            root,
            path: path.clone(),
            artifact_root: artifact_root.clone(),
            hydration: parking_lot::Mutex::new(RecoveryHydration {
                contexts: BTreeMap::new(),
                acquisition: RecoveredArtifactAcquisition::new(&artifact_root),
            }),
        });
        owner.validate_owner()?;
        store
            .ensure_ready()
            .map_err(|error| SessionError::RecoveryStore(Box::new(error)))?;
        let recovery::LoadedDomainGraph {
            graph,
            state: domain_state,
            origin: attach_origin,
        } = recovery::load_or_create_domain_graph(
            Arc::clone(&store),
            domain,
            self.id.0,
            self.log.generation(),
        )?;
        let recovered_log = self.hydrate_recovery_graph(
            &graph,
            &store,
            &owner,
            domain_state.allocation_ceiling,
            settlement,
        )?;
        owner.validate_owner()?;
        let current = store
            .read_domain(domain)
            .map_err(|error| SessionError::RecoveryStore(Box::new(error)))?
            .ok_or(SessionError::WrongPublicManifestTicket)?;
        if current != domain_state {
            return Err(SessionError::WrongPublicManifestTicket);
        }
        self.log = recovered_log;
        self.value_generation = domain_state.allocation_ceiling;
        self.allocation_floor = domain_state.allocation_ceiling;
        self.generation_lease = None;
        self.local_generation_issued = false;
        self.durable_graph = Some(DurableDeclarationGraph {
            owner: Some(owner),
            readiness_lifetime: Arc::new(()),
            path,
            store,
            domain_id: domain,
            store_revision: domain_state.revision,
            allocation_ceiling: domain_state.allocation_ceiling,
            artifact_root,
            attach_origin,
            graph,
        });
        Ok(())
    }
    pub(super) fn hydrate_recovery_graph(
        &self,
        graph: &recovery::RecoveryGraph,
        store: &RunRecoveryStore,
        owner: &OwnedRecoveryManifest,
        allocation_ceiling: Generation,
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
    ) -> Result<DeclLog, SessionError> {
        let invalid = |detail: String| SessionError::RecoveryManifest {
            path: owner.path.clone(),
            detail,
        };
        store
            .ensure_ready()
            .map_err(|error| SessionError::RecoveryStore(Box::new(error)))?;
        let mut roots = BTreeSet::new();
        for surface in graph.public_surfaces() {
            if let Some(root) = &surface.context_root {
                roots.insert(root.clone());
            }
            if let Some(generation) = surface.declaration_root {
                let node = graph
                    .node(generation)
                    .map_err(|error| recovery::graph_error(&owner.path, error))?
                    .ok_or_else(|| invalid("recovered public root is absent".into()))?;
                roots.insert(node.context_root.clone());
            }
        }
        hydrate_context_roots(graph, owner, &roots)?;
        let mut log = DeclLog::new();
        if !log.restore_high_water(allocation_ceiling) {
            return Err(invalid(
                "could not restore burned declaration identities".into(),
            ));
        }
        for surface in graph.public_surfaces() {
            let Some(generation) = surface.declaration_root else {
                continue;
            };
            if log.recovered_at(generation).is_some() {
                continue;
            }
            let node = graph
                .node(generation)
                .map_err(|error| recovery::graph_error(&owner.path, error))?
                .ok_or_else(|| invalid("recovered public root is absent".into()))?;
            let context = cached_context(owner, &node.context_root)?.exact().clone();
            let lexical = context.lexical_graph().to_vec();
            validate_recovery_native_markers(&node, &context).map_err(invalid)?;
            if node.lexical_roots.len() != 1 {
                return Err(invalid(
                    "recovered declaration tip has no unique lexical root".into(),
                ));
            }
            let root = node.lexical_roots[0].clone();
            let projection = graph
                .interface_projection(&surface.owner, &BTreeMap::new())
                .map_err(|error| invalid(error.to_string()))?;
            let mut exports = Vec::new();
            for head in projection.values() {
                let recovery::RecoveryHead::Available { export, .. } = head else {
                    return Err(invalid(
                        "public declaration root lacks exact interface evidence".into(),
                    ));
                };
                exports.push(recovered_export(export).ok_or_else(|| {
                    invalid("unsupported durable declaration export identity".into())
                })?);
            }
            let instances = recovered_instances(&node.instances)
                .ok_or_else(|| invalid("unsupported durable instance identity".into()))?;
            let family_closure = node
                .instances
                .family_consistency_closure
                .iter()
                .map(recovered_identity)
                .collect::<Option<Vec<_>>>()
                .ok_or_else(|| invalid("unsupported durable family closure identity".into()))?;
            let evidence = Arc::new(certify_recovered_declaration_tip_in_context(
                context,
                RecoveryDeclarationSelection {
                    origin: match node.kind {
                        recovery::RecoveryNodeKind::Join => RecoveryDeclarationOrigin::Join,
                        recovery::RecoveryNodeKind::Authored => {
                            RecoveryDeclarationOrigin::Authored {
                                generation: generation.0,
                                introduced_exports: node
                                    .exports
                                    .iter()
                                    .map(recovered_export)
                                    .collect::<Option<Vec<_>>>()
                                    .ok_or_else(|| {
                                        invalid(
                                            "unsupported durable authored export identity".into(),
                                        )
                                    })?,
                            }
                        }
                    },
                    root: root.clone(),
                    lexical: lexical.clone(),
                    exports,
                    instances,
                    family_closure,
                },
                &self.extra_include,
                settlement,
            )?);
            let source_surface = evidence.source_surface().clone();
            let imports = graph
                .workbench_imports(generation)
                .map_err(|error| invalid(error.to_string()))?;
            let turn = render::DeclTurn {
                normalized: DeclarationSource {
                    prologue: Default::default(),
                    body: String::new(),
                },
                external_imports: SourceImports::new(),
                sources: Vec::new(),
                workbench_imports: SourceImports::from_specs(imports),
                items: evidence
                    .exports()
                    .iter()
                    .map(ExportItem::try_from)
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(|error| invalid(error.to_string()))?,
                value_types: BTreeMap::new(),
                retracts: Vec::new(),
                parent: None,
            };
            if !log.restore_recovered(
                generation,
                node.kind,
                render::RecoveredDeclaration {
                    turn,
                    evidence,
                    surface: source_surface,
                },
            ) {
                return Err(invalid(
                    "recovered tip conflicts with its burned module identity".into(),
                ));
            }
        }
        Ok(log)
    }
}

pub(super) fn validate_recovery_native_markers(
    node: &recovery::RecoveryNode,
    context: &tidepool_toolchain::declaration_join::ExactDeclarationContext,
) -> Result<(), String> {
    let expected = match node.kind {
        recovery::RecoveryNodeKind::Authored => {
            let original = context
                .authored_native_root(node.id.0)
                .map_err(|error| error.to_string())?;
            authored_native_dependencies(context, original).map_err(|error| error.to_string())?
        }
        recovery::RecoveryNodeKind::Join => {
            let owners = node
                .exports
                .iter()
                .flat_map(|export| std::iter::once(&export.identity).chain(export.children.iter()))
                .map(
                    |identity| tidepool_toolchain::declaration_join::ExactModuleIdentity {
                        unit: identity.unit.clone(),
                        module: identity.module.clone(),
                    },
                )
                .collect();
            native_binding_dependencies(
                context
                    .authored_native_binding_custody_requirements(&owners)
                    .map_err(|error| error.to_string())?,
            )
        }
    };
    let expected = expected.into_iter().collect::<BTreeSet<_>>();
    let actual = node
        .live_dependencies
        .iter()
        .cloned()
        .collect::<BTreeSet<_>>();
    if actual.len() != node.live_dependencies.len() || actual != expected {
        return Err(
            "recovery live dependencies differ from verified original native requirements".into(),
        );
    }
    Ok(())
}

fn recovered_identity(identity: &recovery::RecoverySymbolIdentity) -> Option<ExportIdentity> {
    let namespace = match identity.namespace.as_str() {
        "value" => ExportNamespace::Value,
        "type" => ExportNamespace::Type,
        "constructor" => ExportNamespace::Constructor,
        "field" => ExportNamespace::Field,
        _ => return None,
    };
    let record_parent = match &identity.record_parent {
        None => None,
        Some(parent)
            if parent.unit == identity.unit
                && parent.module == identity.module
                && parent.namespace == "type"
                && parent.record_parent.is_none() =>
        {
            Some(parent.occurrence.clone())
        }
        Some(_) => return None,
    };
    Some(ExportIdentity {
        unit: identity.unit.clone(),
        module: identity.module.clone(),
        namespace,
        occurrence: identity.occurrence.clone(),
        record_parent,
    })
}

fn recovered_export(export: &recovery::RecoveryExport) -> Option<DeclarationExport> {
    Some(DeclarationExport {
        kind: match export.kind {
            recovery::RecoveryExportKind::Value => DeclarationKind::Value,
            recovery::RecoveryExportKind::Type => DeclarationKind::Type,
            recovery::RecoveryExportKind::Class => DeclarationKind::Class,
        },
        head: recovered_identity(&export.identity)?,
        children: export
            .children
            .iter()
            .map(recovered_identity)
            .collect::<Option<_>>()?,
    })
}

fn recovered_instances(
    inventory: &recovery::RecoveryInstanceInventory,
) -> Option<InstanceInventory> {
    Some(InstanceInventory {
        classes: inventory
            .classes
            .iter()
            .filter(|instance| instance.selected)
            .map(|instance| {
                Some(ClassInstanceEvidence {
                    dfun: recovered_identity(&instance.dfun)?,
                    class: recovered_identity(&instance.class)?,
                    selected_axioms: instance
                        .selected_axioms
                        .iter()
                        .map(recovered_identity)
                        .collect::<Option<_>>()?,
                })
            })
            .collect::<Option<_>>()?,
        families: inventory
            .selected_family_axioms
            .iter()
            .map(recovered_identity)
            .collect::<Option<_>>()?,
    })
}

/// Stage compiler facts through their owning scoped state. Absence has no
/// compiler representation; unchanged committed custody avoids rematerialization.
pub(super) fn stage_public_compiler_context(
    graph: &recovery::RecoveryGraph,
    root: &Path,
    context: Option<&recovery::ScopedCompilerContext>,
    previous: Option<&tidepool_toolchain::exact_context::ContextRoot>,
) -> Result<
    (
        recovery::RecoveryGraph,
        Option<recovery::PreparedCompilerContext>,
    ),
    SessionError,
> {
    match context {
        Some(context) => graph
            .stage_compiler_context(root, context, previous)
            .map(|(graph, context)| (graph, Some(context))),
        None => Ok((graph.clone(), None)),
    }
}

#[cfg(test)]
mod origin_tests {
    use super::*;
    use crate::session::recovery_test_fixture::RecoveryFixture;

    #[test]
    fn attachment_origin_preserves_created_empty_and_published_presence() {
        let run = tempfile::tempdir().unwrap();
        let fixture = RecoveryFixture::create(run.path());
        let id = fresh_session_id();
        let session_root = run.path().join("session");
        let open = || SessionLib::open(id, &session_root, ModuleEnv::standalone_default()).unwrap();

        let mut created = open();
        tidepool_testing::with_settlement(|settlement| {
            fixture.attach_root(&mut created, settlement)
        })
        .unwrap();
        assert_eq!(
            created.recovered_domain_presence().unwrap(),
            RecoveredDomainPresence::Absent
        );
        drop(created);

        let mut empty = open();
        tidepool_testing::with_settlement(|settlement| fixture.attach_root(&mut empty, settlement))
            .unwrap();
        assert_eq!(
            empty.recovered_domain_presence().unwrap(),
            RecoveredDomainPresence::Empty
        );
        let owner =
            RecoveryPublicOwner::new(&tidepool_repr::ActorPath::parse("root").unwrap(), 1).unwrap();
        let mut session = PersistentSession::new(Some(empty), 1024);
        let public = session.mint_isolated_scope();
        session
            .initialize_durable_public_scope(owner, public)
            .unwrap();
        drop(session);

        let mut published = open();
        tidepool_testing::with_settlement(|settlement| {
            fixture.attach_root(&mut published, settlement)
        })
        .unwrap();
        assert_eq!(
            published.recovered_domain_presence().unwrap(),
            RecoveredDomainPresence::Published
        );
    }
}

#[cfg(test)]
mod lazy_tests {
    use super::*;
    use crate::session::recovery_test_fixture::RecoveryFixture;
    use tidepool_testing::effect_surface::TestEffectSurface;

    use crate::session::world_cell_test_support::{
        bootstrap_world_for, execute_fixture_cell_for, source_action_with_original, FixtureOutput,
        InputRecipe,
    };

    fn library(root: &Path, effects: &TestEffectSurface) -> SessionLib {
        SessionLib::open(
            fresh_session_id(),
            root.join("haskell-session"),
            ModuleEnv::standalone_default(),
        )
        .unwrap()
        .with_validation_include(effects.include_paths().to_vec())
    }

    fn owner() -> RecoveryPublicOwner {
        RecoveryPublicOwner::new(&tidepool_repr::ActorPath::parse("root/lazy").unwrap(), 1).unwrap()
    }

    fn assert_lexical_probe_requires_admission(
        context: Arc<tidepool_toolchain::declaration_join::ExactDeclarationContext>,
        lexical_root: &tidepool_toolchain::declaration_join::ExactModuleIdentity,
        effects: &TestEffectSurface,
        root: &Path,
        generation: u64,
    ) {
        // A recovered declaration issues this lexical root. A finite probe
        // cannot assume an entire workbench's source imports are available.
        let preamble = insert_preamble_imports(
            "{-# LANGUAGE DataKinds #-}\nmodule HydrationProbe where\nimport Prelude\nimport Control.Monad.Freer (Eff)\n",
            &lexical_root.module,
        );
        let templates = [TurnTemplate {
            kind: TemplateSelector::Expr,
            source: assemble_expression_module(
                &preamble,
                "__result",
                effects.row(),
                "{{TURN}}",
                ExpressionLift::Effectful,
            ),
        }];
        let include = effects
            .include_paths()
            .iter()
            .map(PathBuf::as_path)
            .collect::<Vec<_>>();
        let TurnResult::Expr { compiled, .. } = tidepool_testing::with_settlement(|settlement| {
            run_turn(
                TurnRequest {
                    exact_context: Some(Arc::new(
                        tidepool_toolchain::declaration_join::ExactCompileContext::new(context),
                    )),
                    session_id: None,
                    turn_text: "pure (answer (41 :: Int))",
                    templates: &templates,
                    include: &include,
                    session_root: root,
                    inject_modules: &[],
                    gen: generation,
                    verdict: None,
                    retained_imports: &[],
                },
                settlement,
            )
        })
        .unwrap() else {
            panic!("the original probe must compile as an expression");
        };
        let mut resident = ResidentSession::from_persistent_for_test(
            frunk::HNil,
            FixtureOutput,
            PersistentSession::new(None, 1024 * 1024),
        );
        let source = resident.mint_isolated_scope_with_lease().unwrap();
        resident
            .set_run_context(crate::session::SessionRunContext {
                lexical_scope: source.scope(),
                ..crate::session::SessionRunContext::ROOT
            })
            .unwrap();
        let result = source_action_with_original(
            &mut resident,
            source.original_source().clone(),
            |resident, settlement| {
                resident.run_with_sites("immutable_context_probe", compiled.code(), settlement)
            },
        );
        assert!(matches!(
            result,
            Err(ResidentError::Prepared(
                PreparedRuntimeError::CertifiedTargetOwners { .. }
            ))
        ));
    }

    fn assert_recovered_world_values(cold: SessionLib, effects: &TestEffectSurface) {
        let recipe = InputRecipe::capture(
            effects.preamble().to_owned(),
            effects.row().to_owned(),
            effects.include_paths().to_vec(),
        );
        let mut state = PersistentSession::new(Some(cold), 1024 * 1024);
        let public = state.recover_public_scope(&owner()).unwrap();
        let source = state.adopt_initial_notebook_scope(public).unwrap();
        let mut resident =
            ResidentSession::from_persistent_for_test(frunk::HNil, FixtureOutput, state);
        bootstrap_world_for(&mut resident, &recipe, &source);
        let execution = Arc::new(
            source_action_with_original(
                &mut resident,
                source.original_source().clone(),
                |resident, _| resident.begin_durable_private_execution(&owner(), public),
            )
            .unwrap(),
        );
        // makeResult calls the historical answer. The public head resolves
        // the replacement. Both share the same admitted execution.
        let private = execution.private_scope();
        execute_fixture_cell_for(
            &mut resident,
            &source,
            &recipe,
            &execution,
            concat!(
                "let originalAnswer = case makeResult (41 :: Int) of { HiddenResult n -> n }\n",
                "let currentAnswer = answer (41 :: Int)\n",
                "if originalAnswer == 42 && currentAnswer == 141 ",
                "then pure () else error \"wrong recovered declaration\"",
            ),
        );
        resident
            .set_run_context(SessionRunContext {
                lexical_scope: private,
                ..SessionRunContext::ROOT
            })
            .unwrap();
        for (name, expected) in [("originalAnswer", "42"), ("currentAnswer", "141")] {
            let (id, ..) = resident.current_binding_in(private, name).unwrap();
            let custody = resident
                .retain_binding_custody_in(private, name, id)
                .unwrap()
                .unwrap();
            assert_eq!(
                resident.render_retained_preview(&custody, 64).as_deref(),
                Some(expected)
            );
        }
    }

    #[test]
    fn held_recovery_contexts_still_require_current_run_paths_and_store() {
        use std::sync::atomic::{AtomicBool, Ordering};
        struct RevocableOwner {
            held: Arc<crate::session::recovery_test_fixture::TestRunOwner>,
            admitted: AtomicBool,
        }
        impl RecoveryRunAuthority for RevocableOwner {
            fn owns_run(&self, root: &Path) -> std::io::Result<bool> {
                Ok(self.admitted.load(Ordering::SeqCst) && self.held.owns_run(root)?)
            }
        }
        let run = tempfile::tempdir().unwrap();
        let fixture = RecoveryFixture::create(run.path());
        let artifact_root = run.path().join("artifacts");
        std::fs::create_dir(&artifact_root).unwrap();
        let artifact_root = artifact_root.canonicalize().unwrap();
        let graph = recovery::load_or_create_domain_graph(
            fixture.store.clone(),
            RecoveryDomainId::Root,
            fresh_session_id().0,
            Generation(0),
        )
        .unwrap()
        .graph;
        let context = tidepool_toolchain::declaration_join::ExactDeclarationContext::empty();
        let (candidate, context) = graph
            .stage_compiler_context(
                &artifact_root,
                &recovery::ScopedCompilerContext::new(Arc::new(context)),
                None,
            )
            .unwrap();
        let root = context.root().clone();
        let staged = candidate
            .candidate()
            .prepare(graph.store_revision(), graph.high_water())
            .unwrap()
            .with_compiler_context(Some(context))
            .unwrap();
        let (graph, installation) = match staged.commit() {
            super::StoreDisposition::Committed(value) => value,
            _ => panic!("context fixture must commit before recovery acquisition"),
        };
        installation.installed_blocking().unwrap();
        let authority = Arc::new(RevocableOwner {
            held: fixture.owner.clone(),
            admitted: AtomicBool::new(true),
        });
        let owner = OwnedRecoveryManifest {
            authority: authority.clone(),
            root: run.path().canonicalize().unwrap(),
            path: fixture.store.path().to_path_buf(),
            artifact_root: artifact_root.clone(),
            hydration: parking_lot::Mutex::new(RecoveryHydration {
                contexts: BTreeMap::new(),
                acquisition: RecoveredArtifactAcquisition::new(&artifact_root),
            }),
        };
        let roots = BTreeSet::from([root]);
        hydrate_context_roots(&graph, &owner, &roots).unwrap();
        assert_eq!(owner.hydration.lock().contexts.len(), 1);
        authority.admitted.store(false, Ordering::SeqCst);
        assert!(matches!(
            hydrate_context_roots(&graph, &owner, &roots),
            Err(SessionError::RecoveryManifest { .. })
        ));
        authority.admitted.store(true, Ordering::SeqCst);
        hydrate_context_roots(&graph, &owner, &roots).unwrap();
        let moved = run.path().join("moved-artifacts");
        std::fs::rename(&artifact_root, &moved).unwrap();
        assert!(matches!(
            hydrate_context_roots(&graph, &owner, &roots),
            Err(SessionError::RecoveryManifest { .. })
        ));
        std::fs::rename(&moved, &artifact_root).unwrap();
        hydrate_context_roots(&graph, &owner, &roots).unwrap();
        std::fs::rename(
            fixture.store.path(),
            run.path().join("retained-recovery.sqlite"),
        )
        .unwrap();
        let replacement = RunRecoveryStore::create(fixture.store.path()).unwrap();
        assert_ne!(fixture.store.database_id(), replacement.database_id());
        assert!(matches!(
            hydrate_context_roots(&graph, &owner, &roots),
            Err(SessionError::RecoveryStore(_))
        ));
        assert_eq!(owner.hydration.lock().contexts.len(), 1);
    }

    #[test]
    fn cold_hydration_demands_only_selected_contexts_and_preserves_older_shadowed_native_context() {
        tidepool_testing::eval_harness::require_extract();
        let effects = TestEffectSurface::minimal(&[]).unwrap();
        let run = tempfile::tempdir().unwrap();
        let fixture = RecoveryFixture::create(run.path());
        let mut lib = library(run.path(), &effects);
        tidepool_testing::with_settlement(|settlement| fixture.attach_root(&mut lib, settlement))
            .unwrap();
        let crate::session::exact_recovery_acceptance_tests::PublishedShadowRecovery {
            old_root,
            old_lexical_root,
            old_selection,
            current_root,
            current_lexical_root,
        } = crate::session::exact_recovery_acceptance_tests::published_shadow_recovery(
            lib,
            &effects,
            owner(),
        );
        let authority = Arc::clone(&fixture.owner);
        drop(fixture);
        let authored_tree = run.path().join("haskell-session/Tidepool/Session");
        assert!(
            authored_tree.is_dir(),
            "the producer must have authored its session modules"
        );
        std::fs::remove_dir_all(authored_tree).unwrap();

        let fixture = RecoveryFixture::reopen(Arc::clone(&authority));
        let mut cold = library(run.path(), &effects);
        tidepool_testing::with_settlement(|settlement| fixture.attach_root(&mut cold, settlement))
            .unwrap();
        let state = cold.durable_graph.as_ref().unwrap();
        let retained = state.owner.as_ref().unwrap();
        let before_old = retained.hydration.lock().acquisition.work();
        hydrate_context_roots(&state.graph, retained, &BTreeSet::from([old_root.clone()])).unwrap();
        let after_old = retained.hydration.lock().acquisition.work();
        let independent = OwnedRecoveryManifest {
            authority: retained.authority.clone(),
            root: retained.root.clone(),
            path: retained.path.clone(),
            artifact_root: retained.artifact_root.clone(),
            hydration: parking_lot::Mutex::new(RecoveryHydration {
                contexts: BTreeMap::new(),
                acquisition: RecoveredArtifactAcquisition::new(&retained.artifact_root),
            }),
        };
        hydrate_context_roots(
            &state.graph,
            &independent,
            &BTreeSet::from([old_root.clone()]),
        )
        .unwrap();
        let fresh_old = independent.hydration.lock().acquisition.work();
        assert!(fresh_old.read_bytes > 0);
        assert!(after_old.read_bytes - before_old.read_bytes < fresh_old.read_bytes);
        eprintln!("cold hydration acquisition: before_old={before_old:?} after_old={after_old:?} independent_old={fresh_old:?}");
        let older = cached_context(retained, &old_root).unwrap().exact().clone();
        assert_eq!(
            older.artifact_view().capture_graph_selection(),
            old_selection
        );
        let newer = cold
            .recovered_public_compiler_context(&owner())
            .unwrap()
            .unwrap()
            .exact()
            .clone();
        {
            let expected = state.graph.acquire_context(&old_root).unwrap();
            let other = state.graph.acquire_context(&current_root).unwrap();
            let selection = expected.snapshot().graph_selection().unwrap();
            let descriptors = older.artifact_view().descriptors();
            assert!(!descriptors.is_empty());
            let mut products = Vec::new();
            let mut interfaces = Vec::new();
            let mut joins = Vec::new();
            let mut values = Vec::new();
            for descriptor in &descriptors {
                let artifact = state.graph.artifact(descriptor.id).unwrap().unwrap();
                match artifact.as_ref() {
                    recovery::RecoveryArtifactClosure::PackageCode(_) => {
                        panic!("source hydration fixture contains package code")
                    }
                    recovery::RecoveryArtifactClosure::Home(reference) => {
                        products.push(reference.clone())
                    }
                    recovery::RecoveryArtifactClosure::ModuleInterface(reference) => {
                        interfaces.push(reference.clone())
                    }
                    recovery::RecoveryArtifactClosure::Join(reference) => {
                        joins.push(reference.clone())
                    }
                    recovery::RecoveryArtifactClosure::ValueInterface(reference) => {
                        values.push(reference.clone())
                    }
                }
            }
            let mut stage = retained
                .hydration
                .lock()
                .acquisition
                .stage_inputs(&products, &interfaces, &joins, &values)
                .unwrap();
            let inventory = stage
                .capture_bound(
                    &products,
                    &interfaces,
                    &joins,
                    &values,
                    &descriptors,
                    &selection.bindings,
                    &expected.snapshot().binding_dependencies().unwrap(),
                )
                .unwrap();
            let work = stage.work();
            assert_eq!(
                (work.read_bytes, work.hash_bytes, work.decoded_bytes),
                (0, 0, 0)
            );
            let matching = inventory
                .context_for_expected_snapshot(&old_root, &expected)
                .unwrap();
            assert_eq!(
                matching.artifact_view().capture_graph_selection(),
                old_selection
            );
            let error = inventory
                .context_for_expected_snapshot(&old_root, &other)
                .unwrap_err();
            assert!(matches!(
                error,
                tidepool_toolchain::CompileError::CompilerEvidence(error)
                    if matches!(*error,
                        tidepool_toolchain::certified_products::CertificationError::ContextRootMismatch)
            ));
        }
        let shared = older
            .artifact_view()
            .artifact_ids()
            .into_iter()
            .collect::<BTreeSet<_>>()
            .intersection(&newer.artifact_view().artifact_ids().into_iter().collect())
            .copied()
            .collect::<BTreeSet<_>>();
        assert!(!shared.is_empty());
        assert_eq!(retained.hydration.lock().acquisition.work(), after_old);
        eprintln!("cold hydration shared payloads: {}", shared.len());
        assert_lexical_probe_requires_admission(
            older,
            &old_lexical_root,
            &effects,
            cold.include_dir(),
            8001,
        );
        assert_lexical_probe_requires_admission(
            newer,
            &current_lexical_root,
            &effects,
            cold.include_dir(),
            8002,
        );
        assert_recovered_world_values(cold, &effects);
        drop(fixture);

        let database = run.path().join("recovery.sqlite");
        let connection = rusqlite::Connection::open(&database).unwrap();
        assert_eq!(
            connection
                .execute(
                    "DELETE FROM blocks WHERE cid=?1",
                    [old_root.cid().to_bytes()]
                )
                .unwrap(),
            1
        );
        drop(connection);
        let fixture = RecoveryFixture::reopen(Arc::clone(&authority));
        let mut cold = library(run.path(), &effects);
        tidepool_testing::with_settlement(|settlement| fixture.attach_root(&mut cold, settlement))
            .unwrap();
        assert!(cold.validate_recovered_public_owner(&owner()).unwrap());
        let state = cold.durable_graph.as_ref().unwrap();
        let error = hydrate_context_roots(
            &state.graph,
            state.owner.as_ref().unwrap(),
            &BTreeSet::from([old_root.clone()]),
        )
        .unwrap_err();
        assert!(
            matches!(error, SessionError::RecoverySnapshot(error) if matches!(*error, tidepool_toolchain::exact_context::SnapshotError::MissingBlock(cid) if cid == *old_root.cid()))
        );
        drop(cold);
        drop(fixture);

        let connection = rusqlite::Connection::open(&database).unwrap();
        assert_eq!(
            connection
                .execute(
                    "DELETE FROM blocks WHERE cid=?1",
                    [current_root.cid().to_bytes()]
                )
                .unwrap(),
            1
        );
        drop(connection);
        let fixture = RecoveryFixture::reopen(authority);
        let mut refused = library(run.path(), &effects);
        assert!(tidepool_testing::with_settlement(
            |settlement| fixture.attach_root(&mut refused, settlement)
        )
        .is_err());
        assert!(refused.durable_graph.is_none());
        assert_eq!(refused.generation(), Generation(0));
    }
}
