//! Capture of a public Haskell actor launch entry.
//!
//! The child entry is an existentially row-typed Haskell closure. Rust never
//! decodes that row: it claims the request's declared live payload and later
//! starts it through `ResidentSession::run_rooted_entry`, the same entry
//! primitive used by green threads.

use std::collections::BTreeSet;
use tidepool_bridge::HaskellValue;
use tidepool_bridge::{BridgeError, FromHaskell};
use tidepool_codegen::suspension::RealmId;
use tidepool_effect::dispatch::DispatchEffect;
use tidepool_repr::{DataConTable, Generation};
use tidepool_runtime::session::{MaterializedFacade, OutputSink, ResidentHole, ResidentSession};

use crate::generated::actor::ActorReq;
use crate::ActorDescriptor;
pub use tidepool_bridge_effects::{
    ArgonEffort, Backend, DeepSeekReasoning, Model, OpenAIModel, OpenAIReasoning, Reasoning,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, tidepool_bridge_derive::FromHaskell)]
pub enum WorkerLifetime {
    InvocationOwned,
    ActorOwned,
    RunOwned,
    InScope(tidepool_bridge_effects::ResourceScopeId),
}

#[derive(Debug, Clone, PartialEq, Eq, tidepool_bridge_derive::FromHaskell)]
pub enum SpawnContextWire {
    CapturedSpawn(String),
    FreshSpawn(String),
}

#[derive(Debug, Clone, tidepool_bridge_derive::ToHaskell)]
pub enum SpawnRetainedResources {
    #[haskell(module = "Tidepool.Effects.Core")]
    SpawnRetainedWorkspace(tidepool_bridge_effects::WtWorktreeHandle),
    #[haskell(module = "Tidepool.Effects.Core")]
    SpawnRetainedActor(
        (i64, i64),
        Option<tidepool_bridge_effects::WtWorktreeHandle>,
    ),
}

#[derive(Debug, Clone, tidepool_bridge_derive::ToHaskell)]
pub enum SpawnError {
    #[haskell(module = "Tidepool.Effects.Core")]
    SpawnRefused(String),
    #[haskell(module = "Tidepool.Effects.Core")]
    SpawnPartialFailure(
        SpawnRetainedResources,
        crate::lineage::SpawnCleanupOutcome,
        String,
    ),
}

pub(crate) struct SpawnDefinition {
    pub permission: crate::ModelPermission,
    pub selection: tidepool_bridge_effects::ModelSelectionEnvelope,
    pub context: SpawnContextWire,
    pub workspace: crate::fork_workspace::SpawnWorkspaceWire,
}

pub(crate) struct ActorStartRequest {
    pub model_permissions: Vec<tidepool_bridge_effects::ModelGrantRequest>,
    pub label: String,
    pub profile: ActorEffectProfileWire,
    pub workspace: Option<tidepool_bridge_effects::WtWorkspaceHandle>,
}

#[derive(tidepool_bridge_derive::FromHaskell)]
pub enum ActorEffectProfileWire {
    ActorSelectedProfile(Vec<ActorEffectKeyWire>),
}

impl ActorEffectProfileWire {
    fn resolve(self) -> Vec<ActorEffectKeyWire> {
        match self {
            Self::ActorSelectedProfile(keys) => keys,
        }
    }
}

pub use crate::nominal_keys::ActorEffectKeyWire;

/// One parked parent continuation paired with exclusive ownership of its child
/// entry. Its issuing session and compiler provenance travel with the value.
pub struct ResidentActorStart {
    pub(crate) parent_hole: ResidentHole,
    pub(crate) child: CapturedChildLaunch,
}

pub(crate) struct CapturedChildLaunch {
    pub requested_effects: Vec<crate::ActorEffectKey>,
    pub model_permissions: Vec<tidepool_bridge_effects::ModelGrantRequest>,
    pub lifetime: WorkerLifetime,
    pub descriptor: ActorDescriptor,
    pub spawn: Option<SpawnDefinition>,
    pub entry: crate::MailboxValue,
    pub launch_worktrees: Vec<String>,
    pub record_workspace: Option<tidepool_bridge_effects::WtWorkspaceHandle>,
    pub seed: Option<ChildSessionSeed>,
    pub exit_destination: Option<std::sync::Arc<crate::owned_result::RequestResultDestination>>,
}

/// Allocator floors captured before the parent checkout is released.
/// The descriptor separately retains the selected compiler interfaces.
pub(crate) struct ChildSessionSeed {
    pub val_generation: Generation,
    pub declaration_high_water: Option<Generation>,
}

#[derive(Debug, thiserror::Error)]
pub enum ActorStartCaptureError {
    #[error(transparent)]
    SourceAdmission(
        #[from] crate::resident_workbench::generation_admission::GenerationAdmissionError,
    ),
    #[error(transparent)]
    Session(#[from] tidepool_runtime::session::SessionError),
    #[error(transparent)]
    Resident(#[from] tidepool_runtime::session::ResidentError),
    #[error(transparent)]
    Decode(#[from] BridgeError),
    #[error("actor start decoder received a non-start request")]
    UnexpectedRequest,
    #[error("actor start suspended without its child entry live payload")]
    MissingEntry,
    #[error(transparent)]
    ExactExports(#[from] tidepool_runtime::session::ExactExportError),
    #[error(transparent)]
    Facade(#[from] tidepool_runtime::session::ExactFacadeError),
    #[error("actor export `{head}` drifted from rooted definition {expected:?} to {actual:?}")]
    ShadowDrift {
        head: String,
        expected: tidepool_runtime::NominalHead,
        actual: tidepool_toolchain::declaration_join::ExportIdentity,
    },
    #[error("actor export `{head}` has more than one rooted nominal incarnation: {identities:?}")]
    AmbiguousIncarnation {
        head: String,
        identities: Vec<tidepool_runtime::NominalHead>,
    },
    #[error("actor start has no live declaration plane")]
    NoCompileView,
    #[error(transparent)]
    CompileView(#[from] crate::ActorCompileViewError),
    #[error("invalid model permission request: {0}")]
    ModelPermissions(String),
}

impl ResidentActorStart {
    /// Decode and claim a newly suspended start request while the resident
    /// machine is checked out. The entry root is born in the unpublished
    /// child's resource scope so parent cleanup cannot revoke a successfully accepted
    /// child computation.
    pub fn capture<H, O>(
        session: &mut ResidentSession<H, O>,
        parent_hole: ResidentHole,
        request: &HaskellValue,
        table: &DataConTable,
        actor_context: &crate::ActorSessionContext,
        base_include: &[std::path::PathBuf],
        settlement: &mut dyn FnMut(tidepool_runtime::CompilerTransactionClose),
    ) -> Result<Self, ActorStartCaptureError>
    where
        H: DispatchEffect<O> + Send,
        O: OutputSink + Sync,
    {
        let session_id = actor_context.placement.session;
        let parent_actor = actor_context.actor;
        let (label, site, profile, permissions, workspace) =
            match ActorReq::from_value(request, table)? {
                ActorReq::ActorStartWith(label, site, _, profile, permissions, workspace) => {
                    (label, site, profile, permissions, workspace)
                }
                _ => return Err(ActorStartCaptureError::UnexpectedRequest),
            };
        let model_permissions =
            serde_json::from_value(tidepool_runtime::value_to_json(&permissions, table, 0))
                .map_err(|error: serde_json::Error| {
                    ActorStartCaptureError::ModelPermissions(error.to_string())
                })?;
        let site = u64::try_from(site).map_err(|_| ActorStartCaptureError::UnexpectedRequest)?;
        let witness = session.original_result_type_witness(site, &parent_hole)?;
        let destination = std::sync::Arc::new(crate::owned_result::RequestResultDestination::new(
            parent_actor,
            session_id,
            witness,
            session.acquire_session_residency(),
        ));
        let mut captured = Self::capture_decoded(
            session,
            parent_hole,
            ActorStartRequest {
                model_permissions,
                label,
                profile,
                workspace,
            },
            actor_context,
            base_include,
            settlement,
        )?;
        captured.child.exit_destination = Some(destination);
        Ok(captured)
    }

    pub(crate) fn capture_spawn<H, O>(
        session: &mut ResidentSession<H, O>,
        parent_hole: ResidentHole,
        context: SpawnContextWire,
        workspace: crate::fork_workspace::SpawnWorkspaceWire,
        effects: Vec<ActorEffectKeyWire>,
        label: Option<String>,
        permission: crate::ModelPermission,
        selection: tidepool_bridge_effects::ModelSelectionEnvelope,
        model_permissions: Vec<tidepool_bridge_effects::ModelGrantRequest>,
        instructions: Option<String>,
        lifetime: WorkerLifetime,
        limits: Option<(i64, i64)>,
        actor_context: &crate::ActorSessionContext,
        base_include: &[std::path::PathBuf],
        settlement: &mut dyn FnMut(tidepool_runtime::CompilerTransactionClose),
    ) -> Result<Self, ActorStartCaptureError>
    where
        H: DispatchEffect<O> + Send,
        O: OutputSink + Sync,
    {
        let _source_claim = actor_context.source_dependency().claim()?;
        let session_id = actor_context.placement.session;
        let parent_actor = actor_context.actor;
        let captured = matches!(&context, SpawnContextWire::CapturedSpawn(_));
        if !matches!(
            (permission.operation, captured),
            (crate::ModelOperation::ForkAgent, true) | (crate::ModelOperation::SpawnAgent, false)
        ) {
            return Err(ActorStartCaptureError::ModelPermissions(
                "launch effect does not match captured/fresh context".into(),
            ));
        }
        let declaration_high_water = session.declaration_generation_high_water()?;
        let child_realm = RealmId::fresh();
        let entry = session
            .live_payload_handle_owned_by(parent_hole.cont_id(), child_realm)?
            .ok_or(ActorStartCaptureError::MissingEntry)?;
        // Only the explicit installer closure's exact dependencies cross a
        // fresh context boundary; ambient parent lexical bindings do not.
        let facades = materialize_entry_facades(
            session,
            entry.provenance(),
            actor_context,
            base_include,
            settlement,
        )?;
        if !facades.is_empty() && declaration_high_water.is_none() {
            return Err(ActorStartCaptureError::NoCompileView);
        }
        let keys: Vec<_> = effects.into_iter().map(Into::into).collect();
        let fresh = matches!(&context, SpawnContextWire::FreshSpawn(_));
        let independent_machine = fresh && !keys.contains(&crate::ActorEffectKey::RepoEvent);
        let seed = independent_machine.then(|| ChildSessionSeed {
            val_generation: session.val_gen(),
            declaration_high_water,
        });
        let (child_session, lexical_scope) = if independent_machine {
            (
                tidepool_runtime::session::fresh_session_id(),
                tidepool_codegen::scope::ScopeId::ROOT,
            )
        } else {
            (session_id, session.mint_isolated_scope())
        };
        let checkpoint = match &context {
            SpawnContextWire::CapturedSpawn(token) => Some(token.clone()),
            SpawnContextWire::FreshSpawn(_) => None,
        };
        let mut descriptor = ActorDescriptor::new_optional(
            label,
            crate::ActorPlacement {
                session: child_session,
                resource_scope: child_realm,
                lexical_scope,
            },
        )
        .with_capabilities(crate::ActorCapabilities::default().with_effect_keys(keys.clone()))
        .admit_independent_world()
        .with_creator(parent_actor)
        .with_checkpoint_token(checkpoint)
        .with_source_imports(crate::ActorSourceImports::from_exact_facades(&facades))
        .with_instructions(instructions)
        .with_fork_budget(limits);
        if lifetime != WorkerLifetime::RunOwned {
            descriptor = descriptor.with_supervisor_parent(parent_actor);
        }
        Ok(Self {
            parent_hole,
            child: CapturedChildLaunch {
                requested_effects: keys,
                model_permissions,
                lifetime,
                descriptor,
                spawn: Some(SpawnDefinition {
                    permission,
                    selection,
                    context,
                    workspace,
                }),
                entry: crate::MailboxValue::new(session_id, entry),
                launch_worktrees: Vec::new(),
                record_workspace: None,
                seed,
                exit_destination: None,
            },
        })
    }

    pub(crate) fn capture_decoded<H, O>(
        session: &mut ResidentSession<H, O>,
        parent_hole: ResidentHole,
        request: ActorStartRequest,
        actor_context: &crate::ActorSessionContext,
        base_include: &[std::path::PathBuf],
        settlement: &mut dyn FnMut(tidepool_runtime::CompilerTransactionClose),
    ) -> Result<Self, ActorStartCaptureError>
    where
        H: DispatchEffect<O> + Send,
        O: OutputSink + Sync,
    {
        let (_source_claim, prerequisite) = actor_context.claim_child_source()?;
        let ActorStartRequest {
            model_permissions,
            label,
            profile,
            workspace,
        } = request;
        let session_id = actor_context.placement.session;
        let parent_actor = actor_context.actor;
        let effects: Vec<crate::ActorEffectKey> =
            profile.resolve().into_iter().map(Into::into).collect();
        let capabilities = crate::ActorCapabilities::default().with_effect_keys(effects.clone());
        let declaration_high_water = session.declaration_generation_high_water()?;
        let child_realm = RealmId::fresh();
        let entry = session
            .live_payload_handle_owned_by(parent_hole.cont_id(), child_realm)?
            .ok_or(ActorStartCaptureError::MissingEntry)?;
        let facades = materialize_entry_facades(
            session,
            entry.provenance(),
            actor_context,
            base_include,
            settlement,
        )?;
        if !facades.is_empty() && declaration_high_water.is_none() {
            return Err(ActorStartCaptureError::NoCompileView);
        }
        let independent_machine = !capabilities
            .effect_keys()
            .contains(&crate::ActorEffectKey::RepoEvent);
        let seed = independent_machine.then(|| ChildSessionSeed {
            val_generation: session.val_gen(),
            declaration_high_water,
        });
        let (launch_session, lexical_scope) = if independent_machine {
            (
                tidepool_runtime::session::fresh_session_id(),
                tidepool_codegen::scope::ScopeId::ROOT,
            )
        } else {
            (session_id, session.mint_isolated_scope())
        };
        let descriptor = ActorDescriptor::new(
            label,
            crate::ActorPlacement {
                session: launch_session,
                resource_scope: child_realm,
                lexical_scope,
            },
        )
        .with_capabilities(capabilities)
        .admit_dependent_world(prerequisite)
        .with_creator(parent_actor)
        .with_supervisor_parent(parent_actor)
        .with_source_imports(crate::ActorSourceImports::from_exact_facades(&facades));
        Ok(Self {
            parent_hole,
            child: CapturedChildLaunch {
                requested_effects: effects,
                model_permissions,
                lifetime: WorkerLifetime::ActorOwned,
                descriptor,
                spawn: None,
                entry: crate::MailboxValue::new(session_id, entry),
                launch_worktrees: Vec::new(),
                record_workspace: workspace,
                seed,
                exit_destination: None,
            },
        })
    }
}

fn materialize_entry_facades<H, O>(
    session: &ResidentSession<H, O>,
    provenance: &tidepool_runtime::session::ProgramProvenance,
    context: &crate::ActorSessionContext,
    base_include: &[std::path::PathBuf],
    settlement: &mut dyn FnMut(tidepool_runtime::CompilerTransactionClose),
) -> Result<Vec<MaterializedFacade>, ActorStartCaptureError>
where
    H: DispatchEffect<O> + Send,
    O: OutputSink + Sync,
{
    materialize_nominal_facades(
        session,
        context,
        base_include,
        rooted_incarnations(provenance)?,
        NominalUse::Entry,
        settlement,
    )
}

/// Select only the notebook Names in this request site's original input, reply
/// and progress contracts. Package and workspace names keep their declared imports.
pub(crate) fn materialize_request_facades<H, O>(
    session: &ResidentSession<H, O>,
    layout: &tidepool_runtime::RequestInputLayout<'_>,
    context: &crate::ActorSessionContext,
    base_include: &[std::path::PathBuf],
    settlement: &mut dyn FnMut(tidepool_runtime::CompilerTransactionClose),
) -> Result<Vec<MaterializedFacade>, ActorStartCaptureError>
where
    H: DispatchEffect<O> + Send,
    O: OutputSink + Sync,
{
    let signatures = layout.signatures();
    let heads = std::iter::once(layout.input().signature())
        .chain(std::iter::once(signatures.reply()))
        .chain(signatures.progress())
        .flat_map(|signature| signature.names())
        .filter(|name| name.namespace() == "type")
        .map(|name| tidepool_runtime::NominalHead {
            unit: name.unit().to_owned(),
            module: name.module().to_owned(),
            name: name.occurrence().to_owned(),
        });
    materialize_nominal_facades(
        session,
        context,
        base_include,
        nominal_incarnations(heads, NominalUse::Request)?,
        NominalUse::Request,
        settlement,
    )
}

/// An entry's authored code requires its captured names. A typed request can
/// carry a value opaquely when its original name is hidden at submission.
#[derive(Clone, Copy)]
enum NominalUse {
    Entry,
    Request,
}

impl NominalUse {
    fn selected<T>(
        self,
        result: Result<T, ActorStartCaptureError>,
    ) -> Result<Option<T>, ActorStartCaptureError> {
        match (self, result) {
            (
                Self::Request,
                Err(
                    ActorStartCaptureError::ShadowDrift { .. }
                    | ActorStartCaptureError::AmbiguousIncarnation { .. }
                    | ActorStartCaptureError::ExactExports(
                        tidepool_runtime::session::ExactExportError::UnknownExport { .. },
                    ),
                ),
            ) => Ok(None),
            (_, result) => result.map(Some),
        }
    }
}

fn materialize_nominal_facades<H, O>(
    session: &ResidentSession<H, O>,
    context: &crate::ActorSessionContext,
    base_include: &[std::path::PathBuf],
    rooted: std::collections::BTreeMap<String, tidepool_runtime::NominalHead>,
    purpose: NominalUse,
    settlement: &mut dyn FnMut(tidepool_runtime::CompilerTransactionClose),
) -> Result<Vec<MaterializedFacade>, ActorStartCaptureError>
where
    H: DispatchEffect<O> + Send,
    O: OutputSink + Sync,
{
    use tidepool_toolchain::declaration_join::{ExportIdentity, ExportNamespace};
    if rooted.is_empty() {
        return Ok(Vec::new());
    }
    let mut inherited = context.source_imports.exact_facades()?;
    inherited.sort_by(|left, right| left.module_name().cmp(right.module_name()));
    let scope = session.run_context().lexical_scope;
    let view = session
        .compile_view_in(scope)
        .ok_or(ActorStartCaptureError::NoCompileView)?;
    let projections = inherited
        .iter()
        .map(|facade| facade.projection().clone())
        .collect();
    let inputs = tidepool_runtime::session::RuntimeCompileInputs::new(None, projections)
        .map_err(tidepool_runtime::session::SessionError::Compile)?;
    let mut local = Vec::new();
    let mut selections: std::collections::BTreeMap<usize, Vec<ExportIdentity>> = Default::default();
    let mut select = |name: String, expected: tidepool_runtime::NominalHead| {
        let wanted = ExportIdentity {
            unit: expected.unit.clone(),
            module: expected.module.clone(),
            namespace: ExportNamespace::Type,
            occurrence: name.clone(),
            record_parent: None,
        };
        match session.exact_exports_in_namespace(scope, ExportNamespace::Type, &[&name]) {
            Ok(surface) => {
                let actual = surface
                    .declarations()
                    .first()
                    .ok_or(tidepool_runtime::session::ExactExportError::UncertifiedExports)?;
                validate_original_head(&expected, &actual.head)?;
                local.push(name);
            }
            Err(tidepool_runtime::session::ExactExportError::UnknownExport { .. }) => {
                let selected_name = &name;
                let candidates = inherited
                    .iter()
                    .enumerate()
                    .flat_map(|(index, facade)| {
                        facade
                            .projection()
                            .receipt()
                            .exports()
                            .iter()
                            .filter(move |export| {
                                export.head.namespace == ExportNamespace::Type
                                    && export.head.occurrence == *selected_name
                            })
                            .map(move |export| (index, export))
                    })
                    .collect::<Vec<_>>();
                let identities: BTreeSet<_> = candidates
                    .iter()
                    .map(|(_, export)| tidepool_runtime::NominalHead {
                        unit: export.head.unit.clone(),
                        module: export.head.module.clone(),
                        name: export.head.occurrence.clone(),
                    })
                    .collect();
                if identities.len() > 1 {
                    return Err(ActorStartCaptureError::AmbiguousIncarnation {
                        head: name,
                        identities: identities.into_iter().collect(),
                    });
                }
                let Some((index, actual)) = candidates.first() else {
                    return Err(tidepool_runtime::session::ExactExportError::UnknownExport {
                        scope,
                        name,
                    }
                    .into());
                };
                validate_original_head(&expected, &actual.head)?;
                if candidates.iter().any(|(_, other)| *other != *actual) {
                    return Err(
                        tidepool_runtime::session::ExactExportError::UncertifiedExports.into(),
                    );
                }
                selections.entry(*index).or_default().push(wanted);
            }
            Err(error) => return Err(error.into()),
        }
        Ok(())
    };
    for (name, expected) in rooted {
        purpose.selected(select(name, expected))?;
    }
    // Resolve nominal identities before composing compiler inputs. An
    // unrelated original conflict must not mask shadowing or ambiguity.
    let actor_view = context.compile_view_with_inputs(view.clone(), inputs)?;
    let include = actor_view.include_paths(base_include);
    let mut facades = Vec::new();
    if !local.is_empty() {
        let names = local.iter().map(String::as_str).collect::<Vec<_>>();
        let surface = session.exact_exports_in_namespace(scope, ExportNamespace::Type, &names)?;
        facades.push(session.materialize_facade(&surface, &view, settlement)?);
    }
    for (index, selected) in selections {
        if let Some(facade) = session.select_facade_exact_exports(
            &inherited[index],
            &selected,
            &include,
            actor_view.session_root(),
            settlement,
        )? {
            facades.push(facade);
        }
    }
    Ok(facades)
}

fn rooted_incarnations(
    provenance: &tidepool_runtime::session::ProgramProvenance,
) -> Result<std::collections::BTreeMap<String, tidepool_runtime::NominalHead>, ActorStartCaptureError>
{
    nominal_incarnations(
        provenance.sites().into_iter().flat_map(|site| {
            site.heads
                .into_iter()
                .chain(site.inputs.into_iter().flat_map(|input| input.heads))
        }),
        NominalUse::Entry,
    )
}

fn nominal_incarnations(
    heads: impl Iterator<Item = tidepool_runtime::NominalHead>,
    purpose: NominalUse,
) -> Result<std::collections::BTreeMap<String, tidepool_runtime::NominalHead>, ActorStartCaptureError>
{
    let mut rooted: std::collections::BTreeMap<String, BTreeSet<tidepool_runtime::NominalHead>> =
        Default::default();
    for head in heads.filter(|head| {
        tidepool_repr::SessionModule::from_module_name(&head.module)
            .is_some_and(|module| module.kind == tidepool_repr::SessionModuleKind::Lib)
    }) {
        rooted.entry(head.name.clone()).or_default().insert(head);
    }
    rooted
        .into_iter()
        .filter_map(|(head, identities)| {
            if identities.len() != 1 {
                purpose
                    .selected(Err(ActorStartCaptureError::AmbiguousIncarnation {
                        head,
                        identities: identities.into_iter().collect(),
                    }))
                    .transpose()
            } else {
                Some(Ok((
                    head,
                    identities.into_iter().next().expect("one rooted identity"),
                )))
            }
        })
        .collect()
}

fn validate_original_head(
    expected: &tidepool_runtime::NominalHead,
    actual: &tidepool_toolchain::declaration_join::ExportIdentity,
) -> Result<(), ActorStartCaptureError> {
    use tidepool_toolchain::declaration_join::ExportNamespace;
    if actual.unit != expected.unit
        || actual.module != expected.module
        || actual.occurrence != expected.name
        || actual.namespace != ExportNamespace::Type
        || actual.record_parent.is_some()
    {
        return Err(ActorStartCaptureError::ShadowDrift {
            head: expected.name.clone(),
            expected: expected.clone(),
            actual: actual.clone(),
        });
    }
    Ok(())
}

#[cfg(test)]
fn validate_head_incarnations(
    declarations: &[tidepool_toolchain::declaration_join::DeclarationExport],
    provenance: &tidepool_runtime::session::ProgramProvenance,
) -> Result<(), ActorStartCaptureError> {
    for (head, expected) in rooted_incarnations(provenance)? {
        let actual = declarations
            .iter()
            .find(|export| {
                export.head.namespace == tidepool_toolchain::declaration_join::ExportNamespace::Type
                    && export.head.occurrence == head
            })
            .ok_or(tidepool_runtime::session::ExactExportError::UncertifiedExports)?;
        validate_original_head(&expected, &actual.head)?;
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use std::sync::Arc;
    use tidepool_codegen::suspension::RealmId;
    use tidepool_runtime::session::turn;

    #[test]
    fn family_launch_installers_match_the_runtime_live_payload_policy() {
        use tidepool_effect::LivePayloadPolicy;
        use tidepool_protocol::effects::agent_launch::{fork_agent, spawn_agent};

        for effect in [fork_agent(), spawn_agent()] {
            let (constructor, field) = effect
                .verbs
                .iter()
                .find_map(|verb| {
                    verb.args
                        .iter()
                        .position(|argument| argument.name == "install")
                        .map(|field| (verb.ctor, field))
                })
                .expect("model launch schema retains its installer");
            assert_eq!(
                LivePayloadPolicy::HASKELL_EFFECT_VALUE,
                LivePayloadPolicy::ValueField(field),
                "{constructor} installer must cross as the runtime's retained live value"
            );
        }
    }

    #[test]
    fn generated_actor_key_bridge_decodes_every_active_nominal_key() {
        use super::ActorEffectKeyWire;
        use tidepool_bridge::{FromHaskell, HaskellValue};
        use tidepool_repr::{DataCon, DataConId, DataConTable};
        for (index, wire) in ActorEffectKeyWire::ALL.iter().copied().enumerate() {
            let key = crate::ActorEffectKey::from(wire);
            assert_eq!(key, crate::ActorEffectKey::ALL[index]);
            assert_eq!(Some(wire.haskell_constructor()), key.haskell_constructor());
            let name = wire.haskell_constructor();
            let id = DataConId(index as u64 + 1);
            let mut table = DataConTable::new();
            let constructor = DataCon {
                identity: tidepool_repr::execution_schema::ConstructorIdentity {
                    symbol: tidepool_repr::execution_schema::SymbolIdentity {
                        unit: "fixture".into(),
                        module: "Tidepool.Effects.Core".into(),
                        namespace: "constructor".into(),
                        occurrence: name.into(),
                        record_parent: None,
                    },
                    family: tidepool_repr::execution_schema::TypeIdentity {
                        symbol: tidepool_repr::execution_schema::SymbolIdentity {
                            unit: "fixture".into(),
                            module: "Tidepool.Effects.Core".into(),
                            namespace: "type".into(),
                            occurrence: "ActorEffectKey".into(),
                            record_parent: None,
                        },
                        version: tidepool_repr::execution_schema::TypeVersion::GhcAbi([1; 16]),
                    },
                },
                id,
                name: name.into(),
                tag: index as u32 + 1,
                rep_arity: 0,
                field_bangs: vec![],
                qualified_name: Some(format!("Tidepool.Effects.Core.{name}")),
                type_name: "ActorEffectKey".into(),
            };
            table.insert_checked(constructor.clone()).unwrap();
            let decoded =
                ActorEffectKeyWire::from_value(&HaskellValue::Con(id, Vec::new()), &table).unwrap();
            assert_eq!(crate::ActorEffectKey::from(decoded), key);
            let foreign_id = DataConId(index as u64 + 10_000);
            let mut foreign = constructor;
            foreign.id = foreign_id;
            foreign.identity.symbol.module = "Foreign.Keys".into();
            foreign.identity.family.symbol.module = "Foreign.Keys".into();
            foreign.qualified_name = Some(format!("Foreign.Keys.{name}"));
            table.insert_checked(foreign).unwrap();
            assert!(ActorEffectKeyWire::from_value(
                &HaskellValue::Con(foreign_id, Vec::new()),
                &table
            )
            .is_err());
        }
    }

    proptest::proptest! {
        #[test]
        fn selected_rows_preserve_attenuation_through_descendant_histories(
            rows in proptest::collection::vec(proptest::collection::vec(0usize..5, 0..7), 1..7),
            permitted in 0u8..32,
            initial_depth in 0u16..7,
            initial_width in 0u16..4,
        ) {
            use crate::{ActorCapabilities, ActorEffectKey as Key, DescendantBudget};
            let keys = [Key::AgentLaunch, Key::Replies, Key::Actor, Key::Commands, Key::Reflect];
            let mut mask = permitted;
            let mut depth = initial_depth;
            let mut width = initial_width;
            let mut parent = ActorCapabilities::default()
                .with_effect_keys(keys.iter().enumerate()
                    .filter(|(index, _)| mask & (1 << index) != 0)
                    .map(|(_, key)| *key).collect())
                .with_descendant_budget(DescendantBudget {
                    maximum_depth: depth,
                    maximum_active_children: Some(width),
                });
            for row in rows {
                let requested = row.iter().fold(0u8, |bits, index| bits | (1 << index));
                let unique = requested.count_ones() as usize == row.len();
                let expected = depth > 0 && width > 0 && unique && requested & !mask == 0;
                let selected = row.iter().map(|index| keys[*index]).collect::<Vec<_>>();
                let admission = parent.preview_child(
                    ActorCapabilities::default().with_effect_keys(selected.clone()), None,
                );
                proptest::prop_assert_eq!(admission.is_ok(), expected);
                if let Ok(child) = admission {
                    mask = requested;
                    if mask & 1 != 0 {
                        depth -= 1;
                    } else {
                        depth = 0;
                        width = 0;
                    }
                    proptest::prop_assert_eq!(child.effect_keys(), selected.as_slice());
                    proptest::prop_assert_eq!(child.descendants(), DescendantBudget {
                        maximum_depth: depth,
                        maximum_active_children: Some(width),
                    });
                    parent = child;
                }
            }
        }

        #[test]
        fn rooted_nominal_references_converge_only_for_the_same_original(
            copies in 1usize..12,
            foreign in proptest::prelude::any::<bool>(),
            generation in 1u64..100,
        ) {
            let first = original_nominal();
            let mut heads = vec![first.clone(); copies];
            let mut other = first;
            if foreign { other.unit = "foreign".into(); }
            other.module = format!("Tidepool.Session.Lib.G{generation}");
            heads.push(other.clone());
            let same = !foreign && generation == 1;
            let result = super::rooted_incarnations(&nominal_provenance(heads.clone()));
            proptest::prop_assert_eq!(result.is_ok(), same);
            if let Ok(rooted) = result { proptest::prop_assert_eq!(rooted.len(), 1); }

            let mut separate = original_nominal();
            separate.name = "Separate".into();
            heads.push(separate.clone());
            let request = super::nominal_incarnations(heads.into_iter(), super::NominalUse::Request).unwrap();
            proptest::prop_assert_eq!(request.get(&separate.name), Some(&separate));
            proptest::prop_assert_eq!(request.contains_key(&other.name), same);
        }

        #[test]
        fn selected_profiles_preserve_exact_keys_and_parent_refusal(
            selected in proptest::collection::vec(0usize..5, 0..9),
            allowed in proptest::prelude::any::<u8>(),
        ) {
            use super::ActorEffectKeyWire as Wire;
            use crate::ActorEffectKey as Key;
            let keys = [Key::Actor, Key::Commands, Key::Jev, Key::Source, Key::Reflect];
            let expected = selected.iter().map(|index| keys[*index]).collect::<Vec<_>>();
            let wire = selected.iter().map(|index| match index {
                0 => Wire::EffectActor,
                1 => Wire::EffectCommands,
                2 => Wire::EffectJev,
                3 => Wire::EffectSource,
                _ => Wire::EffectReflect,
            }).collect();
            let actual = super::ActorEffectProfileWire::ActorSelectedProfile(wire).resolve();
            let actual = actual.into_iter().map(Key::from).collect::<Vec<_>>();
            proptest::prop_assert_eq!(&actual, &expected);
            let permitted = keys.into_iter().enumerate()
                .filter(|(index, _)| allowed & (1 << index) != 0)
                .map(|(_, key)| key).collect::<Vec<_>>();
            let parent = crate::ActorCapabilities::default().with_effect_keys(permitted.clone());
            let child = crate::ActorCapabilities::default().with_effect_keys(actual);
            let unique = expected.iter().copied().collect::<std::collections::HashSet<_>>().len()
                == expected.len();
            let admitted = unique && expected.iter().all(|key| permitted.contains(key));
            proptest::prop_assert_eq!(parent.preview_child(child, None).is_ok(), admitted);
        }
    }

    type FixtureSession =
        tidepool_runtime::session::ResidentSession<frunk::HNil, tidepool_mcp::CapturedOutput>;
    pub(crate) fn prepare_program<H, O>(
        session: &mut super::ResidentSession<H, O>,
        source: &Arc<tidepool_runtime::session::RuntimeLexicalScopeLease>,
        execution: Arc<tidepool_runtime::session::PrivateExecutionAdmission>,
        specification: Arc<tidepool_extract_cmd::WorldCellRecipe>,
    ) -> Result<
        (
            turn::CellCheck,
            tidepool_runtime::session::SettledCellProgram,
        ),
        tidepool_toolchain::CompileError,
    >
    where
        H: super::DispatchEffect<O> + Send,
        O: super::OutputSink + Sync,
    {
        let public = execution.public_scope();
        let settled = session
            .with_source_compiler_transaction(
                source.original_source().clone(),
                tidepool_toolchain::artifacts::CompileWorkload::Foreground,
                tidepool_runtime::CompilerTransactionCancellation::new(),
                None,
                |_| {},
                |session, _| session.prepare_private_execution(execution.clone(), None),
            )
            .unwrap();
        assert!(settled.close().resources_retired());
        let preparation = settled.into_outcome().action.unwrap();
        assert!(!preparation.has_input());

        let settled = source
            .with_source_compiler_transaction(
                tidepool_toolchain::artifacts::CompileWorkload::Foreground,
                tidepool_runtime::CompilerTransactionCancellation::new(),
                None,
                |_| {},
                |owner, _| {
                    turn::prepare_world_cell_plan_admitted(
                        owner,
                        turn::WorldCellPreparation::Private(preparation),
                        specification,
                    )
                },
            )
            .unwrap();
        let plan = match turn::finish_world_cell_plan_admitted(settled) {
            Ok(plan) => plan,
            Err(tidepool_runtime::session::WorldInspectionError::Runtime(
                tidepool_runtime::RuntimeError::Compile(error),
            )) => return Err(error),
            Err(other) => {
                panic!("mixed facade fixture must reach compiler planning: {other:?}")
            }
        };
        let settled = session
            .with_source_compiler_transaction(
                source.original_source().clone(),
                tidepool_toolchain::artifacts::CompileWorkload::Foreground,
                tidepool_runtime::CompilerTransactionCancellation::new(),
                None,
                |_| {},
                |session, _| session.admit_world_planned_cell_with_input(execution, plan, None),
            )
            .unwrap();
        assert!(settled.close().resources_retired());
        let admission = settled.into_outcome().action.unwrap();
        // Admission reserves the machine identity on first use. Preparing
        // either a rejected or a valid program cannot publish anything.
        let before = session.public_visibility_snapshot_in(public).unwrap();
        let settled = source
            .with_source_compiler_transaction(
                tidepool_toolchain::artifacts::CompileWorkload::Foreground,
                tidepool_runtime::CompilerTransactionCancellation::new(),
                None,
                |_| {},
                |owner, report| turn::prepare_cell_program_admitted(owner, admission, report),
            )
            .unwrap();
        let result = turn::finish_cell_program_admitted(settled).map_err(|failure| {
            assert!(failure
                .compiler_close
                .as_ref()
                .is_some_and(|close| close.resources_retired()));
            match failure.cause {
                tidepool_runtime::session::CellCheckCause::Compiler(error) => error,
                cause => panic!("fixture cell failed outside compilation: {cause:?}"),
            }
        });
        assert_eq!(
            session.public_visibility_snapshot_in(public).unwrap(),
            before
        );
        result
    }

    /// Install the same public projection that a completed notebook cell would
    /// expose to actor capture. Keep the original declaration identity distinct
    /// from the generation allocated to its public join.
    pub(crate) fn publish_declaration(
        session: &mut FixtureSession,
        source: &Arc<tidepool_runtime::session::RuntimeLexicalScopeLease>,
        effects: &tidepool_testing::effect_surface::TestEffectSurface,
        text: &str,
    ) -> tidepool_repr::Generation {
        use tidepool_runtime::session::{
            CertifiedDeclarationPublication, ExecutionPublication, PublicManifestCommit,
            PublicationAttempt, PublicationDecision, SessionRunContext,
        };
        crate::resident_workbench::request_tests::install_fixture_world(
            session,
            source,
            effects.include_paths(),
        );
        let settled = session
            .with_source_compiler_transaction(
                source.original_source().clone(),
                tidepool_toolchain::artifacts::CompileWorkload::Foreground,
                tidepool_runtime::CompilerTransactionCancellation::new(),
                None,
                |_| {},
                |session, _| session.begin_ephemeral_private_execution(source.scope()),
            )
            .unwrap();
        assert!(settled.close().resources_retired());
        let execution = Arc::new(settled.into_outcome().action.unwrap());
        let specification = Arc::new(tidepool_extract_cmd::WorldCellRecipe {
            source: text.to_owned(),
            environment: tidepool_extract_cmd::WorldCellEnvironment::Resident {
                preamble: tidepool_runtime::session::resident_world_cell_environment(
                    effects.preamble(),
                    "",
                ),
                effect_row: effects.row().to_owned(),
            },
        });
        let (checked, program) =
            prepare_program(session, source, execution.clone(), specification).unwrap();
        let previous = session.run_context();
        session
            .set_run_context(SessionRunContext {
                lexical_scope: execution.private_scope(),
                ..previous
            })
            .unwrap();
        let settled = session
            .with_source_compiler_transaction(
                source.original_source().clone(),
                tidepool_toolchain::artifacts::CompileWorkload::Foreground,
                tidepool_runtime::CompilerTransactionCancellation::new(),
                None,
                |_| {},
                |session, _| {
                    let prefix = session.begin_cell_program(program).unwrap().unwrap();
                    assert_eq!(checked.items.len(), 1);
                    let item = session
                        .admit_checked_item(prefix, checked.checked_item(0).unwrap())
                        .unwrap();
                    session.adopt_checked_declaration(item).unwrap().generation
                },
            )
            .unwrap();
        assert!(settled.close().resources_retired());
        let generation = settled.into_outcome().action;
        session.set_run_context(previous).unwrap();
        let frozen = session.freeze_private_execution(&execution).unwrap();
        let settled = session
            .with_source_compiler_transaction(
                source.original_source().clone(),
                tidepool_toolchain::artifacts::CompileWorkload::Foreground,
                tidepool_runtime::CompilerTransactionCancellation::new(),
                None,
                |_| {},
                |session, report| {
                    let ExecutionPublication::Declarations(base) = session
                        .restage_ephemeral_execution_publication(frozen)
                        .unwrap()
                    else {
                        panic!("the declaration must be published")
                    };
                    base.certify(report)
                },
            )
            .unwrap();
        assert!(settled.close().resources_retired());
        let CertifiedDeclarationPublication::Accepted(accepted) =
            settled.into_outcome().action.unwrap()
        else {
            panic!("the declaration join must be certified")
        };
        assert!(matches!(
            session
                .attempt_public_manifest(accepted.stage().unwrap(), &PublicationDecision::new())
                .unwrap(),
            PublicationAttempt::Settled(PublicManifestCommit::Ephemeral)
        ));
        session.retire_scope(execution.private_scope());
        generation
    }

    fn capture_facade_unknown_end_control(
        session: &mut tidepool_runtime::session::ResidentSession<
            frunk::HNil,
            tidepool_mcp::CapturedOutput,
        >,
        context: &crate::ActorSessionContext,
        provenance: &tidepool_runtime::session::ProgramProvenance,
        include: &[std::path::PathBuf],
        compiler_work: bool,
    ) {
        use crate::resident_workbench::generation_admission::{
            BootstrapWorld, GenerationAdmissionError, SourceDependency,
        };
        let dependency = SourceDependency::World(BootstrapWorld::new(None));
        let mut context = context.clone();
        context.source_dependency = dependency.clone();
        dependency
            .adopt_final_scope(session, context.placement.lexical_scope)
            .unwrap();
        let services = crate::capabilities::WorkbenchServices::new();
        let owner = services.with_compiler_owner(
            crate::resident_workbench::CompilerCloseOwner::ActorLifecycle(
                crate::RetainedActorExit::new(),
            ),
        );
        let facades = {
            crate::termination::CompilerWorkTicket::run_source_transaction(
                session,
                owner.admit_continuation().unwrap(),
                &dependency,
                |session, settlement| {
                    let facades = super::materialize_entry_facades(
                        session, provenance, &context, include, settlement,
                    )
                    .unwrap();
                    settlement(tidepool_runtime::CompilerTransactionClose::Unconfirmed(
                        tidepool_extract_cmd::CompilerTransactionCloseEvidence::new(
                            tidepool_extract_cmd::CompilerTransactionCloseReason::Cancelled,
                            tidepool_extract_cmd::CompilerTransactionRetirement::DaemonUnobserved {
                                disconnect: None,
                            },
                        ),
                    ));
                    facades
                },
            )
            .unwrap()
        };
        if compiler_work {
            assert!(!facades.is_empty());
            assert!(matches!(
                dependency.claim(),
                Err(GenerationAdmissionError::BootstrapBusy { unconfirmed: 1, .. })
            ));
        } else {
            drop(
                dependency
                    .claim()
                    .expect("empty or unchanged facade selection does not issue compiler work"),
            );
        }
    }

    #[test]
    fn inherited_and_local_capture_preserves_originals_refuses_shadow_and_released_owner() {
        use tidepool_effect::{EffectRunPolicy, LivePayloadPolicy};
        use tidepool_runtime::session::{SessionLib, SessionRunContext};
        let root = tempfile::tempdir().unwrap();
        let effects = tidepool_testing::effect_surface::TestEffectSurface::minimal(&[]).unwrap();
        let mut lib = SessionLib::open(tidepool_repr::SessionId(17), root.path())
            .unwrap()
            .with_validation_include(effects.include_paths().to_vec());
        let recovery = crate::recovery::recovery_test_fixture::RecoveryFixture::create(root.path());
        tidepool_testing::with_settlement(|settlement| recovery.attach_root(&mut lib, settlement));
        let mut session = tidepool_runtime::session::ResidentSession::unbootstrapped(
            frunk::HNil,
            tidepool_mcp::CapturedOutput::new(),
            tidepool_runtime::DEFAULT_NURSERY_SIZE,
            Some(lib),
        );
        let parent_source = session.mint_notebook_scope_with_lease(None).unwrap();
        let parent_scope = parent_source.scope();
        let mut parent_context = selection_context();
        parent_context.placement.lexical_scope = parent_scope;
        session
            .set_run_context(SessionRunContext {
                lexical_scope: parent_scope,
                ..SessionRunContext::ROOT
            })
            .unwrap();
        publish_declaration(
            &mut session,
            &parent_source,
            &effects,
            "data Inherited = Inherited Int\ndata Withheld = Withheld Int",
        );
        let surface = session
            .exact_exports_in(parent_scope, &["Inherited", "Withheld"])
            .unwrap();
        let original = surface
            .declarations()
            .iter()
            .find(|export| export.head.occurrence == "Inherited")
            .unwrap()
            .head
            .clone();
        let materialized = session
            .with_source_compiler_transaction(
                parent_source.original_source().clone(),
                tidepool_toolchain::artifacts::CompileWorkload::Foreground,
                tidepool_runtime::CompilerTransactionCancellation::new(),
                None,
                |_| {},
                |session, settlement| {
                    session.materialize_facade(
                        &surface,
                        &session.compile_view_in(parent_scope).unwrap(),
                        settlement,
                    )
                },
            )
            .unwrap();
        assert!(materialized.close().resources_retired());
        let facade = materialized.into_outcome().action.unwrap();
        let ceiling = session
            .declaration_generation_high_water()
            .unwrap()
            .unwrap();
        let local_provenance = nominal_provenance(vec![tidepool_runtime::NominalHead {
            unit: original.unit.clone(),
            module: original.module.clone(),
            name: original.occurrence.clone(),
        }]);
        capture_facade_unknown_end_control(
            &mut session,
            &parent_context,
            &tidepool_runtime::session::ProgramProvenance::default(),
            effects.include_paths(),
            false,
        );
        // An unconfirmed compiler close retains the source lease. Only
        // inject it after the last operation on this notebook.
        capture_facade_unknown_end_control(
            &mut session,
            &parent_context,
            &local_provenance,
            effects.include_paths(),
            true,
        );
        drop(session);
        drop(parent_source);
        let child_id = tidepool_repr::SessionId(18);
        let mut child_lib = SessionLib::open(child_id, root.path().join("child"))
            .unwrap()
            .with_validation_include(effects.include_paths().to_vec());
        tidepool_testing::with_settlement(|settlement| {
            recovery.attach(
                &mut child_lib,
                tidepool_runtime::session::RecoveryDomainId::Session(child_id),
                settlement,
            )
        });
        let mut session = tidepool_runtime::session::ResidentSession::unbootstrapped(
            frunk::HNil,
            tidepool_mcp::CapturedOutput::new(),
            tidepool_runtime::DEFAULT_NURSERY_SIZE,
            Some(child_lib),
        );
        session
            .initialize_captured_declaration_high_water(ceiling)
            .unwrap();
        let child_source = session.mint_notebook_scope_with_lease(None).unwrap();
        let scope = child_source.scope();
        let mut context = selection_context();
        context.placement.session = child_id;
        context.placement.lexical_scope = scope;
        context.source_imports = crate::ActorSourceImports::from_exact_facades([&facade, &facade]);
        session
            .set_actor_execution(
                SessionRunContext {
                    lexical_scope: scope,
                    ..SessionRunContext::ROOT
                },
                EffectRunPolicy::HandleOrSuspend,
                LivePayloadPolicy::HASKELL_EFFECT_VALUE,
            )
            .unwrap();
        assert!(session
            .compile_view_in(scope)
            .unwrap()
            .library_import_module()
            .is_none());
        assert_eq!(
            session.declaration_generation_high_water().unwrap(),
            Some(ceiling)
        );
        let inherited_head = tidepool_runtime::NominalHead {
            unit: original.unit.clone(),
            module: original.module.clone(),
            name: original.occurrence.clone(),
        };
        let inherited = nominal_provenance(vec![inherited_head.clone(), inherited_head.clone()]);
        // The inherited facade needs no local declarations. Exercise its
        // unconfirmed close on an independent notebook so that neither
        // the failed settlement nor its scope can affect later controls.
        {
            let target = session.mint_notebook_scope_with_lease(None).unwrap();
            let run = session.run_context();
            let mut probe = context.clone();
            probe.placement.lexical_scope = target.scope();
            session
                .set_run_context(SessionRunContext {
                    lexical_scope: target.scope(),
                    ..run
                })
                .unwrap();
            capture_facade_unknown_end_control(
                &mut session,
                &probe,
                &inherited,
                effects.include_paths(),
                true,
            );
            session.set_run_context(run).unwrap();
        }
        let all_inherited = nominal_provenance(
            facade
                .projection()
                .receipt()
                .exports()
                .iter()
                .filter(|export| {
                    export.head.namespace
                        == tidepool_toolchain::declaration_join::ExportNamespace::Type
                })
                .map(|export| tidepool_runtime::NominalHead {
                    unit: export.head.unit.clone(),
                    module: export.head.module.clone(),
                    name: export.head.occurrence.clone(),
                })
                .collect(),
        );
        capture_facade_unknown_end_control(
            &mut session,
            &context,
            &all_inherited,
            effects.include_paths(),
            false,
        );
        let materialized = session
            .with_source_compiler_transaction(
                child_source.original_source().clone(),
                tidepool_toolchain::artifacts::CompileWorkload::Foreground,
                tidepool_runtime::CompilerTransactionCancellation::new(),
                None,
                |_| {},
                |session, settlement| {
                    super::materialize_entry_facades(
                        session,
                        &inherited,
                        &context,
                        effects.include_paths(),
                        settlement,
                    )
                },
            )
            .unwrap();
        assert!(materialized.close().resources_retired());
        let selected = materialized.into_outcome().action.unwrap();
        assert_eq!(selected.len(), 1);
        assert_eq!(selected[0].projection().receipt().exports().len(), 1);
        assert_eq!(
            selected[0].projection().receipt().exports()[0].head,
            original
        );
        let initialized = session
            .with_source_compiler_transaction(
                child_source.original_source().clone(),
                tidepool_toolchain::artifacts::CompileWorkload::Foreground,
                tidepool_runtime::CompilerTransactionCancellation::new(),
                None,
                |_| {},
                |session, _| {
                    session.adopt_initial_notebook_facades(
                        scope,
                        context.source_imports.declaration_projections().unwrap(),
                    )
                },
            )
            .unwrap();
        assert!(initialized.close().resources_retired());
        initialized.into_outcome().action.unwrap();
        let local_generation = publish_declaration(
            &mut session,
            &child_source,
            &effects,
            "data Local = Local Int",
        );
        let local = session
            .exact_exports_in(scope, &["Local"])
            .unwrap()
            .declarations()[0]
            .head
            .clone();
        assert!(local_generation > ceiling);
        let mixed = nominal_provenance(vec![
            inherited_head.clone(),
            tidepool_runtime::NominalHead {
                unit: local.unit.clone(),
                module: local.module.clone(),
                name: local.occurrence.clone(),
            },
        ]);
        let materialized = session
            .with_source_compiler_transaction(
                child_source.original_source().clone(),
                tidepool_toolchain::artifacts::CompileWorkload::Foreground,
                tidepool_runtime::CompilerTransactionCancellation::new(),
                None,
                |_| {},
                |session, settlement| {
                    super::materialize_entry_facades(
                        session,
                        &mixed,
                        &context,
                        effects.include_paths(),
                        settlement,
                    )
                },
            )
            .unwrap();
        assert!(materialized.close().resources_retired());
        let selected = materialized.into_outcome().action.unwrap();
        let actual = selected
            .iter()
            .flat_map(|facade| {
                facade
                    .projection()
                    .receipt()
                    .exports()
                    .iter()
                    .map(|export| export.head.clone())
            })
            .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(actual, [original, local].into_iter().collect());
        let independent = crate::ActorSourceImports::from_exact_facades(&selected);
        let grandchild_id = tidepool_repr::SessionId(19);
        let mut grandchild_lib = SessionLib::open(grandchild_id, root.path().join("grandchild"))
            .unwrap()
            .with_validation_include(effects.include_paths().to_vec());
        tidepool_testing::with_settlement(|settlement| {
            recovery.attach(
                &mut grandchild_lib,
                tidepool_runtime::session::RecoveryDomainId::Session(grandchild_id),
                settlement,
            )
        });
        let mut grandchild = tidepool_runtime::session::ResidentSession::unbootstrapped(
            frunk::HNil,
            tidepool_mcp::CapturedOutput::new(),
            tidepool_runtime::DEFAULT_NURSERY_SIZE,
            Some(grandchild_lib),
        );
        grandchild
            .initialize_captured_declaration_high_water(
                session
                    .declaration_generation_high_water()
                    .unwrap()
                    .unwrap(),
            )
            .unwrap();
        let mut descendant = context.clone();
        descendant.placement.session = grandchild_id;
        descendant.source_imports = independent;
        assert!(matches!(
            descendant.compile_view(session.compile_view_in(scope).unwrap()),
            Err(crate::ActorCompileViewError::WrongSession { .. })
        ));
        let source_owner = grandchild.mint_notebook_scope_with_lease(None).unwrap();
        let public_scope = source_owner.scope();
        descendant.placement.lexical_scope = public_scope;
        let selected_projections = descendant.source_imports.declaration_projections().unwrap();
        // Enter the same actor boundary used before initial World birth. A
        // fenced prerequisite must refuse before selecting any facade or
        // advancing the target scope's compiler-view epoch.
        {
            use crate::resident_workbench::generation_admission::{
                BootstrapWorld, SourceDependency,
            };
            let prerequisite = grandchild.mint_notebook_scope_with_lease(None).unwrap();
            let probe = grandchild
                .mint_notebook_scope_with_lease(Some(prerequisite.clone()))
                .unwrap();
            let world = BootstrapWorld::new(None);
            world.adopt_scope(probe.clone()).unwrap();
            let mut captured = descendant.clone();
            captured.placement.lexical_scope = probe.scope();
            captured.source_dependency = SourceDependency::World(world);
            let before = grandchild
                .public_visibility_snapshot_in(probe.scope())
                .unwrap();
            let before_view = grandchild.compile_view_in(probe.scope()).unwrap();
            assert!(before_view.exact_declaration_context().is_none());
            assert!(before_view.persistent_imports().specs().is_empty());
            let requests = tidepool_extract_cmd::extract_spawn_count();
            let fence = prerequisite.source_admission().fence().unwrap();
            let refused =
                crate::resident_workbench::adopt_initial_actor_facades(&mut grandchild, &captured);
            assert!(matches!(
                refused,
                Err(crate::ResidentActorWorkbenchError::SourceAdmission(
                    tidepool_runtime::session::SourceAdmissionError::Closed { .. }
                ))
            ));
            assert_eq!(
                grandchild
                    .public_visibility_snapshot_in(probe.scope())
                    .unwrap(),
                before
            );
            let refused_view = grandchild.compile_view_in(probe.scope()).unwrap();
            assert!(before_view.is_current_for(&refused_view));
            assert!(refused_view.exact_declaration_context().is_none());
            assert!(refused_view.persistent_imports().specs().is_empty());
            assert_eq!(tidepool_extract_cmd::extract_spawn_count(), requests);
            fence
                .reopen_with(prerequisite.original_source(), |reopen| {
                    assert_eq!(
                        grandchild
                            .public_visibility_snapshot_in(probe.scope())
                            .unwrap(),
                        before
                    );
                    reopen.commit();
                    Ok::<_, ()>(())
                })
                .unwrap()
                .unwrap();
            crate::resident_workbench::adopt_initial_actor_facades(&mut grandchild, &captured)
                .unwrap();
            let after = grandchild
                .public_visibility_snapshot_in(probe.scope())
                .unwrap();
            assert_eq!(after.epoch(), before.epoch() + 1);
            assert!(grandchild
                .compile_view_in(probe.scope())
                .unwrap()
                .exact_declaration_context()
                .is_some());
            crate::resident_workbench::adopt_initial_actor_facades(&mut grandchild, &captured)
                .unwrap();
            assert_eq!(
                grandchild
                    .public_visibility_snapshot_in(probe.scope())
                    .unwrap(),
                after
            );
            assert_eq!(tidepool_extract_cmd::extract_spawn_count(), requests);
        }
        let initialized = grandchild
            .with_source_compiler_transaction(
                source_owner.original_source().clone(),
                tidepool_toolchain::artifacts::CompileWorkload::Foreground,
                tidepool_runtime::CompilerTransactionCancellation::new(),
                None,
                |_| {},
                |session, _| {
                    session
                        .adopt_initial_notebook_facades(public_scope, selected_projections.clone())
                },
            )
            .unwrap();
        assert!(initialized.close().resources_retired());
        initialized.into_outcome().action.unwrap();
        let (captured, _captured_owner) =
            crate::resident_workbench::request_tests::world_query_test_source_files_with_support(
                &[],
                effects.include_paths(),
            );
        descendant.source_layer = crate::ActorSourceRoots::Complete(captured.clone());
        let reference = captured.generation_evidence().unwrap().reference.clone();
        let admitted = grandchild
            .capture_inspection_world_in(public_scope, &reference, source_owner.original_source())
            .unwrap();
        let residency = admitted.residency().clone();
        let settled = source_owner.with_source_compiler_transaction(
            tidepool_toolchain::artifacts::CompileWorkload::Foreground,
            tidepool_runtime::CompilerTransactionCancellation::new(), None, |_| {},
            |owner, _| tidepool_runtime::session::run_admitted_compiler_world(owner, admitted, || {
                captured.capture_compiler_sources().map_err(|error| match error {
                    crate::SourceInspectionError::Unavailable(detail) => tidepool_runtime::session::WorldInspectionError::SourceUnavailable(detail),
                    crate::SourceInspectionError::Unreadable(detail) => tidepool_runtime::session::WorldInspectionError::SourceUnreadable(detail),
                })
            }),
        ).unwrap();
        drop(residency);
        let completed = tidepool_runtime::session::finish_admitted_compiler_world(settled).unwrap();
        assert!(grandchild.install_compiler_world_if_current(
            &completed,
            &reference,
            source_owner.original_source()
        ));
        let initialized_view = grandchild.compile_view_in(public_scope).unwrap();
        let requests_before_repeat = tidepool_extract_cmd::extract_spawn_count();
        let repeated = grandchild
            .with_source_compiler_transaction(
                source_owner.original_source().clone(),
                tidepool_toolchain::artifacts::CompileWorkload::Foreground,
                tidepool_runtime::CompilerTransactionCancellation::new(),
                None,
                |_| {},
                |session, _| {
                    session.adopt_initial_notebook_facades(public_scope, selected_projections)
                },
            )
            .unwrap();
        assert!(repeated.close().resources_retired());
        repeated.into_outcome().action.unwrap();
        assert!(initialized_view.is_current_for(&grandchild.compile_view_in(public_scope).unwrap()));
        assert!(!grandchild
            .capture_inspection_world_in(public_scope, &reference, source_owner.original_source())
            .unwrap()
            .needs_source_capture());
        let different = crate::ActorSourceImports::from_exact_facades([&facade])
            .declaration_projections()
            .unwrap();
        let refused = grandchild
            .with_source_compiler_transaction(
                source_owner.original_source().clone(),
                tidepool_toolchain::artifacts::CompileWorkload::Foreground,
                tidepool_runtime::CompilerTransactionCancellation::new(),
                None,
                |_| {},
                |session, _| session.adopt_initial_notebook_facades(public_scope, different),
            )
            .unwrap();
        assert!(refused.close().resources_retired());
        assert!(matches!(
            refused.into_outcome().action,
            Err(tidepool_runtime::session::SessionError::InitialNotebookFacadesChanged)
        ));
        assert_eq!(
            tidepool_extract_cmd::extract_spawn_count(),
            requests_before_repeat
        );
        assert!(initialized_view.is_current_for(&grandchild.compile_view_in(public_scope).unwrap()));

        let begin = |session: &mut FixtureSession| {
            let settled = session
                .with_source_compiler_transaction(
                    source_owner.original_source().clone(),
                    tidepool_toolchain::artifacts::CompileWorkload::Foreground,
                    tidepool_runtime::CompilerTransactionCancellation::new(),
                    None,
                    |_| {},
                    |session, _| session.begin_ephemeral_private_execution(public_scope),
                )
                .unwrap();
            assert!(settled.close().resources_retired());
            Arc::new(settled.into_outcome().action.unwrap())
        };
        let imports = descendant.world_cell_imports(&Default::default()).unwrap();
        let mut overlap = descendant.clone();
        overlap
            .source_imports
            .for_request(Some(selected.clone().into()));
        assert_eq!(
            overlap.world_cell_imports(&Default::default()).unwrap(),
            imports
        );
        let imports = imports.template_text();
        let recipe = |text: &str| {
            Arc::new(tidepool_extract_cmd::WorldCellRecipe {
                source: text.to_owned(),
                environment: tidepool_extract_cmd::WorldCellEnvironment::Resident {
                    preamble: tidepool_runtime::session::resident_world_cell_environment(
                        effects.preamble(),
                        &imports,
                    ),
                    effect_row: "'[]".to_owned(),
                },
            })
        };
        let withheld = begin(&mut grandchild);
        let refusal = prepare_program(
            &mut grandchild,
            &source_owner,
            withheld.clone(),
            recipe("withheld <- pure (Withheld 1)"),
        );
        match refusal {
            Err(
                tidepool_toolchain::CompileError::Diagnostics(diagnostics)
                | tidepool_toolchain::CompileError::InputRejected(diagnostics),
            ) => {
                assert!(
                    diagnostics
                        .iter()
                        .any(|diagnostic| diagnostic.message.contains("Withheld")),
                    "actual compiler refusal must identify the withheld constructor"
                );
            }
            Err(other) => {
                panic!("expected typed compiler lexical refusal for Withheld, got {other:?}")
            }
            Ok(_) => panic!("unselected Withheld cannot acquire lexical permission"),
        }
        assert_eq!(grandchild.scope_binding_count(withheld.private_scope()), 0);
        drop(withheld);
        let execution = begin(&mut grandchild);
        let private_scope = execution.private_scope();
        assert!(matches!(
            descendant.compile_view(grandchild.compile_view_in(private_scope).unwrap()),
            Err(crate::ActorCompileViewError::WrongLexicalScope { .. })
        ));
        grandchild
            .set_run_context(SessionRunContext {
                lexical_scope: private_scope,
                ..SessionRunContext::ROOT
            })
            .unwrap();
        descendant.placement.lexical_scope = private_scope;
        let (checked, program) = prepare_program(&mut grandchild, &source_owner, execution,
            recipe("mixedAnswer <- pure (case (Inherited 20, Local 22) of (Inherited x, Local y) -> x + y)")).unwrap();
        assert_eq!(checked.items.len(), 1);
        let admitted = grandchild
            .with_source_compiler_transaction(
                source_owner.original_source().clone(),
                tidepool_toolchain::artifacts::CompileWorkload::Foreground,
                tidepool_runtime::CompilerTransactionCancellation::new(),
                None,
                |_| {},
                |session, _| {
                    let prefix = session.begin_cell_program(program).unwrap().unwrap();
                    session.admit_checked_item(prefix, checked.checked_item(0).unwrap())
                },
            )
            .unwrap();
        assert!(admitted.close().resources_retired());
        let item = admitted.into_outcome().action.unwrap();
        let turn::TurnResult::Bind {
            bound, compiled, ..
        } = turn::consume_cell_program_item(item.clone()).unwrap()
        else {
            panic!("mixed consumer must be a checked bind");
        };
        let tidepool_runtime::session::resident::CheckedStep::Executable(request) =
            grandchild.checked_step(item.prefix(), item.item()).unwrap()
        else {
            panic!("mixed consumer needs a native image")
        };
        let images = request.prepare().unwrap();
        let executed = grandchild
            .with_source_compiler_transaction(
                source_owner.original_source().clone(),
                tidepool_toolchain::artifacts::CompileWorkload::Foreground,
                tidepool_runtime::CompilerTransactionCancellation::new(),
                None,
                |_| {},
                |session, _| {
                    session.run_checked_item_with_images(compiled.into_code(), &bound, images)
                },
            )
            .unwrap();
        assert!(executed.close().resources_retired());
        let tidepool_runtime::session::ResidentOutcome::Completed { result, .. } =
            executed.into_outcome().action.unwrap()
        else {
            panic!("mixed consumer must complete");
        };
        assert_eq!(result.to_json(), serde_json::json!(42));
        assert_eq!(item.prefix().snapshot().compiler_prefix().next_item(), 1);

        // Give the same spelling a different original owner, then offer the
        // inherited capture to that notebook. Its local owner must win lookup
        // and fail the nominal identity check before any facade is issued.
        let shadow_source = session.mint_notebook_scope_with_lease(None).unwrap();
        let shadow_scope = shadow_source.scope();
        let original_run = session.run_context();
        session
            .set_run_context(SessionRunContext {
                lexical_scope: shadow_scope,
                ..original_run
            })
            .unwrap();
        let mut shadow_context = context.clone();
        shadow_context.placement.lexical_scope = shadow_scope;
        publish_declaration(
            &mut session,
            &shadow_source,
            &effects,
            "data Inherited = Inherited Bool",
        );
        let refusal = tidepool_testing::with_settlement(|settlement| {
            super::materialize_entry_facades(
                &session,
                &inherited,
                &shadow_context,
                effects.include_paths(),
                settlement,
            )
        })
        .unwrap_err();
        assert!(
            matches!(refusal, super::ActorStartCaptureError::ShadowDrift { .. }),
            "{refusal:?}"
        );
        let materialized = session
            .with_source_compiler_transaction(
                shadow_source.original_source().clone(),
                tidepool_toolchain::artifacts::CompileWorkload::Foreground,
                tidepool_runtime::CompilerTransactionCancellation::new(),
                None,
                |_| {},
                |session, settlement| {
                    session.materialize_facade(
                        &session
                            .exact_exports_in(shadow_scope, &["Inherited"])
                            .unwrap(),
                        &session.compile_view_in(shadow_scope).unwrap(),
                        settlement,
                    )
                },
            )
            .unwrap();
        assert!(materialized.close().resources_retired());
        let shadow = materialized.into_outcome().action.unwrap();
        session.set_run_context(original_run).unwrap();
        let mut ambiguous = descendant.clone();
        let ambiguity_source = grandchild.mint_notebook_scope_with_lease(None).unwrap();
        let ambiguity_scope = ambiguity_source.scope();
        assert!(matches!(
            grandchild.exact_exports_in(ambiguity_scope, &["Inherited"]),
            Err(tidepool_runtime::session::ExactExportError::UnknownExport { .. })
        ));
        ambiguous.placement.lexical_scope = ambiguity_scope;
        ambiguous.source_imports =
            crate::ActorSourceImports::from_exact_facades([&facade, &shadow]);
        grandchild
            .set_run_context(SessionRunContext {
                lexical_scope: ambiguity_scope,
                ..SessionRunContext::ROOT
            })
            .unwrap();
        let refusal = tidepool_testing::with_settlement(|settlement| {
            super::materialize_entry_facades(
                &grandchild,
                &inherited,
                &ambiguous,
                effects.include_paths(),
                settlement,
            )
        })
        .unwrap_err();
        assert!(
            matches!(
                refusal,
                super::ActorStartCaptureError::AmbiguousIncarnation { .. }
            ),
            "{refusal:?}"
        );
        context.source_imports.release_capture();
        let refusal = tidepool_testing::with_settlement(|settlement| {
            super::materialize_entry_facades(
                &session,
                &mixed,
                &context,
                effects.include_paths(),
                settlement,
            )
        })
        .unwrap_err();
        assert!(
            matches!(
                refusal,
                super::ActorStartCaptureError::CompileView(
                    crate::ActorCompileViewError::ReleasedDeclarationCapture
                )
            ),
            "{refusal:?}"
        );
    }

    #[test]
    fn empty_provenance_requires_no_child_facade() {
        let (session, root) = facade_selection_fixture();
        let facade = tidepool_testing::with_settlement(|settlement| {
            super::materialize_entry_facades(
                &session,
                &tidepool_runtime::session::ProgramProvenance::default(),
                &selection_context(),
                &[],
                settlement,
            )
        })
        .unwrap();
        assert!(facade.is_empty());
        assert_eq!(
            crate::ActorSourceImports::from_exact_facades(&facade),
            crate::ActorSourceImports::default()
        );
        assert!(!root.path().join("Tidepool/Actor/Surface").exists());
    }

    fn selection_context() -> crate::ActorSessionContext {
        crate::ActorDescriptor::new(
            "selection fixture",
            crate::ActorPlacement {
                session: tidepool_repr::SessionId(17),
                resource_scope: RealmId::ROOT,
                lexical_scope: tidepool_codegen::scope::ScopeId::ROOT,
            },
        )
        .session_context(crate::ActorRef::first(crate::ActorId(17)))
    }

    fn facade_selection_fixture() -> (
        tidepool_runtime::session::ResidentSession<frunk::HNil, tidepool_mcp::CapturedOutput>,
        tempfile::TempDir,
    ) {
        let root = tempfile::tempdir().unwrap();
        let lib =
            tidepool_runtime::session::SessionLib::open(tidepool_repr::SessionId(17), root.path())
                .unwrap();
        (
            tidepool_runtime::session::ResidentSession::unbootstrapped(
                frunk::HNil,
                tidepool_mcp::CapturedOutput::new(),
                tidepool_runtime::DEFAULT_NURSERY_SIZE,
                Some(lib),
            ),
            root,
        )
    }

    #[test]
    fn nonempty_facade_selection_still_refuses_unknown_exports() {
        let (session, root) = facade_selection_fixture();
        let provenance = tidepool_runtime::session::ProgramProvenance::from_sites(&[
            tidepool_runtime::YieldSite {
                input_type_witnesses: Vec::new(),
                site: 17,
                origin: "entry".into(),
                ordinal: 0,
                ty: "Missing".into(),
                modules: vec!["Tidepool.Session.Lib.G1".into()],
                heads: vec![tidepool_runtime::NominalHead {
                    unit: "main".into(),
                    module: "Tidepool.Session.Lib.G1".into(),
                    name: "Missing".into(),
                }],
                inputs: vec![],
                reply_declaration: None,
                request_type_signatures: None,
            },
        ])
        .unwrap();
        assert!(
            matches!(tidepool_testing::with_settlement(|settlement| super::materialize_entry_facades(&session, &provenance, &selection_context(), &[], settlement)),
            Err(super::ActorStartCaptureError::ExactExports(
                tidepool_runtime::session::ExactExportError::UnknownExport { name, .. },
            )) if name == "Missing")
        );
        assert!(!root.path().join("Tidepool/Actor/Surface").exists());
    }

    fn nominal_provenance(
        heads: Vec<tidepool_runtime::NominalHead>,
    ) -> tidepool_runtime::session::ProgramProvenance {
        tidepool_runtime::session::ProgramProvenance::from_sites(&[tidepool_runtime::YieldSite {
            input_type_witnesses: Vec::new(),
            site: 17,
            origin: "entry".into(),
            ordinal: 0,
            ty: "Original".into(),
            modules: heads.iter().map(|head| head.module.clone()).collect(),
            heads,
            inputs: vec![],
            reply_declaration: None,
            request_type_signatures: None,
        }])
        .unwrap()
    }

    fn original_nominal() -> tidepool_runtime::NominalHead {
        tidepool_runtime::NominalHead {
            unit: "main".into(),
            module: "Tidepool.Session.Lib.G1".into(),
            name: "Original".into(),
        }
    }

    fn original_declaration() -> tidepool_toolchain::declaration_join::DeclarationExport {
        use tidepool_toolchain::declaration_join::{
            DeclarationExport, DeclarationKind, ExportIdentity, ExportNamespace,
        };
        let head = original_nominal();
        DeclarationExport {
            kind: DeclarationKind::Type,
            head: ExportIdentity {
                unit: head.unit,
                module: head.module,
                namespace: ExportNamespace::Type,
                occurrence: head.name,
                record_parent: None,
            },
            children: Vec::new(),
        }
    }

    #[test]
    fn facade_nominal_identity_preserves_original_owner_after_join() {
        let provenance = nominal_provenance(vec![original_nominal()]);
        // The facade's current wrapper generation is deliberately not an input
        // to validation: the compiler export retains its original G1 owner.
        super::validate_head_incarnations(&[original_declaration()], &provenance).unwrap();
    }

    #[test]
    fn facade_nominal_identity_refuses_unit_module_namespace_and_ambiguity_drift() {
        use tidepool_toolchain::declaration_join::ExportNamespace;
        let provenance = nominal_provenance(vec![original_nominal()]);
        for foreign_unit in [false, true] {
            let mut actual = original_declaration();
            if foreign_unit {
                actual.head.unit = "foreign".into();
            } else {
                actual.head.module = "Tidepool.Session.Lib.G9".into();
            }
            assert!(matches!(
                super::validate_head_incarnations(&[actual], &provenance),
                Err(super::ActorStartCaptureError::ShadowDrift { .. })
            ));
        }
        let mut value = original_declaration();
        value.head.namespace = ExportNamespace::Value;
        assert!(matches!(
            super::validate_head_incarnations(&[value], &provenance),
            Err(super::ActorStartCaptureError::ExactExports(
                tidepool_runtime::session::ExactExportError::UncertifiedExports
            ))
        ));
        let mut other = original_nominal();
        other.unit = "foreign".into();
        let ambiguous = nominal_provenance(vec![original_nominal(), other]);
        assert!(matches!(
            super::validate_head_incarnations(&[original_declaration()], &ambiguous),
            Err(super::ActorStartCaptureError::AmbiguousIncarnation { .. })
        ));
    }
}
