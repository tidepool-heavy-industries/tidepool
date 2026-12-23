//! Declaration facades narrow an issued lexical interface to selected
//! original export groups and retain their compiler-owned dependencies.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use tidepool_repr::{SessionId, SessionModule};
use tidepool_toolchain::declaration_join::{
    DeclarationExport, ExactModuleIdentity, ExportIdentity, ExportNamespace,
};

use super::lexical_projection::{issue_projection, CapturedDeclaration, CapturedDeclarationBasis};
use super::{CertifiedDeclarationProjection, ExportItem, SessionCompileView};

/// A nonempty selection of original compiler identities from a declared scope.
#[derive(Clone, Debug)]
pub struct ExactExportSurface {
    session: SessionId,
    baseline: Arc<CapturedDeclaration>,
    exports: Vec<DeclarationExport>,
    includes: Vec<PathBuf>,
}

impl ExactExportSurface {
    pub(super) fn capture(
        lib: &super::SessionLib,
        scope: tidepool_codegen::scope::ScopeId,
        selected: BTreeSet<(ExportNamespace, &str)>,
    ) -> Result<Self, ExactExportError> {
        if selected.is_empty() {
            return Err(ExactExportError::EmptySelection);
        }
        let baseline = CapturedDeclarationBasis::capture_private(lib, scope)
            .map_err(|_| ExactExportError::UncertifiedExports)?
            .into_declared()
            .ok_or(ExactExportError::UncertifiedExports)?;
        let mut exports = Vec::with_capacity(selected.len());
        let mut pending: BTreeSet<(ExportNamespace, &str)> = selected;
        for export in baseline.exports() {
            if pending.remove(&(export.head.namespace, export.head.occurrence.as_str())) {
                ExportItem::try_from(export)
                    .map_err(|_| ExactExportError::UnsupportedCertifiedExports)?;
                let mut export = export.clone();
                export.children.sort();
                exports.push(export);
            }
        }
        if !pending.is_empty() {
            return Err(ExactExportError::UncertifiedExports);
        }
        exports.sort_by(|left, right| left.head.cmp(&right.head));
        Ok(Self {
            session: lib.session_id(),
            baseline: Arc::new(baseline),
            exports,
            includes: lib.extra_include.clone(),
        })
    }

    pub fn source_module(&self) -> SessionModule {
        SessionModule::lib(self.baseline.generation())
    }

    pub fn declarations(&self) -> &[DeclarationExport] {
        &self.exports
    }

    /// Issue a selected interface through the same compiler join owner used by
    /// cumulative declaration views. The original modules remain dependencies;
    /// only this interface is a new lexical root.
    pub(super) fn materialize(
        &self,
        view: &SessionCompileView,
        admit: &dyn Fn() -> Result<(), super::SourceAdmissionError>,
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
    ) -> Result<MaterializedFacade, ExactFacadeError> {
        if view.session() != self.session {
            return Err(ExactFacadeError::WrongSession {
                surface: self.session,
                view: view.session(),
            });
        }
        admit().map_err(super::SessionError::SourceAdmission)?;
        self.baseline
            .project(
                &self.exports,
                &self.includes,
                view.session_root(),
                settlement,
            )
            .map(MaterializedFacade)
            .map_err(ExactFacadeError::Projection)
    }
}

/// A selected interface issued by the compiler. Capture, installation and
/// inheritance share this same projection and its exact original identities.
#[derive(Clone, Debug)]
pub struct MaterializedFacade(Arc<CertifiedDeclarationProjection>);

impl MaterializedFacade {
    /// Narrow this issued interface by original identities. The selected groups
    /// and implementation closure come from this owner, never caller evidence.
    pub(super) fn select_exact_exports(
        &self,
        selected: &[ExportIdentity],
        includes: &[PathBuf],
        root: &Path,
        admit: &dyn Fn() -> Result<(), super::SourceAdmissionError>,
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
    ) -> Result<Option<Self>, ExactFacadeError> {
        let inherited = self.projection();
        let wanted: BTreeSet<_> = selected.iter().collect();
        if wanted.is_empty() {
            return Ok(None);
        }
        let exports = wanted
            .into_iter()
            .map(|head| {
                inherited
                    .receipt()
                    .exports()
                    .iter()
                    .find(|export| &export.head == head)
                    .cloned()
                    .ok_or_else(|| ExactFacadeError::UnselectedExport(head.clone()))
            })
            .collect::<Result<Vec<_>, _>>()?;
        if exports == inherited.receipt().exports() {
            return Ok(Some(self.clone()));
        }
        let owner = ExactModuleIdentity {
            unit: inherited.receipt().reserved().unit.clone(),
            module: inherited.module_name().to_owned(),
        };
        let surface = inherited.composition().source_surface();
        admit().map_err(super::SessionError::SourceAdmission)?;
        let projection = issue_projection(
            inherited.context(),
            &owner,
            surface,
            &exports,
            inherited.receipt().instances(),
            inherited.receipt().family_closure(),
            includes,
            root,
            settlement,
        )?;
        Ok(Some(Self(projection)))
    }

    pub fn module_name(&self) -> &str {
        self.0.module_name()
    }

    pub fn projection(&self) -> &Arc<CertifiedDeclarationProjection> {
        &self.0
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ExactFacadeError {
    #[error("declaration {0:?} was not selected by this facade owner")]
    UnselectedExport(ExportIdentity),
    #[error(transparent)]
    Projection(#[from] super::SessionError),
    #[error("exact export surface belongs to session {surface}, not compile view {view}")]
    WrongSession { surface: SessionId, view: SessionId },
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ExactExportError {
    #[error("a declaration surface requires at least one selected head")]
    EmptySelection,
    #[error("selected declaration exports have no compiler-certified original identities")]
    UncertifiedExports,
    #[error("selected compiler-certified exports have an unsupported runtime projection")]
    UnsupportedCertifiedExports,
    #[error("session has no declaration plane")]
    NoDeclarationPlane,
    #[error("scope {0:?} is not live")]
    DeadScope(tidepool_codegen::scope::ScopeId),
    #[error("`{name}` is not an exported declaration in scope {scope:?}")]
    UnknownExport {
        scope: tidepool_codegen::scope::ScopeId,
        name: String,
    },
}

impl super::PersistentSession {
    fn admit_facade_source(
        &self,
        scope: tidepool_codegen::scope::ScopeId,
    ) -> Result<(), super::SourceAdmissionError> {
        let owner = self
            .source_transaction
            .as_ref()
            .ok_or(super::SourceAdmissionError::MissingTransaction)?;
        let target = (scope != tidepool_codegen::scope::ScopeId::ROOT)
            .then(|| self.source_lease_in(scope))
            .transpose()?;
        owner.admit(target)?;
        Ok(())
    }

    pub fn materialize_facade(
        &self,
        surface: &ExactExportSurface,
        view: &SessionCompileView,
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
    ) -> Result<MaterializedFacade, ExactFacadeError> {
        if self.lib().session_id() != view.session() {
            return Err(ExactFacadeError::WrongSession {
                surface: self.lib().session_id(),
                view: view.session(),
            });
        }
        surface.materialize(
            view,
            &|| self.admit_facade_source(view.lexical_scope()),
            settlement,
        )
    }
    pub fn select_facade_exact_exports(
        &self,
        scope: tidepool_codegen::scope::ScopeId,
        facade: &MaterializedFacade,
        selected: &[ExportIdentity],
        includes: &[PathBuf],
        root: &Path,
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
    ) -> Result<Option<MaterializedFacade>, ExactFacadeError> {
        facade.select_exact_exports(
            selected,
            includes,
            root,
            &|| self.admit_facade_source(scope),
            settlement,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tidepool_codegen::scope::ScopeId;

    fn source_action<T>(
        session: &mut super::super::PersistentSession,
        source: &Arc<super::super::RuntimeLexicalScopeLease>,
        action: impl FnOnce(
            &mut super::super::PersistentSession,
            &mut dyn FnMut(crate::CompilerTransactionClose),
        ) -> T,
    ) -> T {
        session
            .with_source_compiler_transaction(
                source.original_source().clone(),
                tidepool_toolchain::artifacts::CompileWorkload::Foreground,
                crate::CompilerTransactionCancellation::new(),
                None,
                |_| {},
                action,
            )
            .unwrap()
            .into_outcome()
            .action
    }

    #[test]
    fn certified_surface_refuses_an_initial_basis() {
        let root = tempfile::tempdir().unwrap();
        let lib = crate::session::SessionLib::open(SessionId(9918), root.path()).unwrap();
        assert!(matches!(
            ExactExportSurface::capture(
                &lib,
                ScopeId::ROOT,
                BTreeSet::from([(ExportNamespace::Value, "answer")])
            ),
            Err(ExactExportError::UncertifiedExports)
        ));
    }

    #[test]
    fn inherited_certified_facade_subset_preserves_original_owners_and_default_visibility() {
        use crate::session::{PersistentSession, SessionLib};
        use tidepool_toolchain::artifacts::{compile_invocation_in_context, CompileInvocation};
        use tidepool_toolchain::declaration_join::{ExactDeclarationContext, ExactModuleIdentity};

        let root = tempfile::tempdir().unwrap();
        let effects = tidepool_testing::effect_surface::TestEffectSurface::minimal(&[]).unwrap();
        let mut lib = SessionLib::open(SessionId(9917), root.path())
            .unwrap()
            .with_validation_include(effects.include_paths().to_vec());
        let recovery = crate::session::recovery_test_fixture::RecoveryFixture::create(root.path());
        tidepool_testing::with_settlement(|settlement| recovery.attach_root(&mut lib, settlement))
            .unwrap();
        let mut session = PersistentSession::new(Some(lib), crate::DEFAULT_NURSERY_SIZE);
        let expected_context = session.lib().current_exact_context_in(ScopeId::ROOT);
        let scope = session.fork_scope(ScopeId::ROOT).unwrap();
        let scope_lease = session.adopt_initial_notebook_scope(scope).unwrap();
        assert_eq!(
            session.lib().scope_tip(scope),
            session.lib().scope_tip(ScopeId::ROOT)
        );
        match (
            expected_context,
            session.lib().current_exact_context_in(scope),
        ) {
            (None, None) => {}
            (Some(expected), Some(captured)) => {
                assert!(Arc::ptr_eq(&captured, &expected));
                assert_eq!(captured.semantic_sha256(), expected.semantic_sha256());
            }
            _ => panic!("detached capture changes the root's exact context"),
        }
        use crate::session::world_cell_test_support::{
            begin_state_fixture_execution, check_state_fixture_cell, declare_state_fixture_cell,
        };
        let recipe = InputRecipe::capture(
            effects.preamble().to_owned(),
            effects.row().to_owned(),
            effects.include_paths().to_vec(),
        );
        let authored = begin_state_fixture_execution(&mut session, &scope_lease, &recipe);
        let scope = authored.private_scope();
        let generation = declare_state_fixture_cell(
            &mut session,
            &authored,
            &recipe,
            concat!(
                "{-# LANGUAGE TypeFamilies #-}\n",
                include_str!("fixtures/inherited-facade-subset.hs")
            ),
        );
        // A matching name in another namespace cannot complete a partial selection.
        assert!(matches!(
            ExactExportSurface::capture(
                session.lib(),
                scope,
                BTreeSet::from([
                    (ExportNamespace::Value, "runHidden"),
                    (ExportNamespace::Value, "Kept")
                ]),
            ),
            Err(ExactExportError::UncertifiedExports)
        ));
        let mut full_surface = session
            .exact_exports_in(
                scope,
                &[
                    "Kept",
                    "KeptClass",
                    "KeptPayload",
                    "runHidden",
                    "Hidden",
                    "HiddenClass",
                    "HiddenPayload",
                ],
            )
            .unwrap();
        // Exercise narrowing a class whose inherited surface already selects
        // only some of its children.
        let class = full_surface
            .exports
            .iter_mut()
            .find(|export| export.head.occurrence == "KeptClass")
            .unwrap();
        assert!(class
            .children
            .iter()
            .any(|child| child.occurrence == "otherKept"));
        class
            .children
            .retain(|child| child.occurrence == "keptNumber");
        let view = session.compile_view_in(scope).unwrap();
        let facade = source_action(&mut session, &scope_lease, |session, settlement| {
            session.materialize_facade(&full_surface, &view, settlement)
        })
        .unwrap();
        let inherited = facade.projection();
        for class in ["KeptClass", "HiddenClass"] {
            assert!(inherited
                .receipt()
                .instances()
                .classes
                .iter()
                .any(|instance| {
                    instance.class.occurrence == class
                        && instance.class.module == SessionModule::lib(generation).module_name()
                }));
        }
        assert!(inherited.receipt().instances().families.len() >= 2);
        let all = inherited
            .receipt()
            .exports()
            .iter()
            .map(|export| export.head.clone())
            .collect::<Vec<_>>();
        let reused = source_action(&mut session, &scope_lease, |session, settlement| {
            session.select_facade_exact_exports(scope, &facade, &all, &[], root.path(), settlement)
        })
        .unwrap()
        .unwrap();
        assert!(Arc::ptr_eq(inherited, reused.projection()));
        let selected = full_surface
            .declarations()
            .iter()
            .filter(|export| {
                matches!(
                    export.head.occurrence.as_str(),
                    "Kept" | "KeptClass" | "KeptPayload" | "runHidden"
                )
            })
            .cloned()
            .collect::<Vec<_>>();
        assert_eq!(selected.len(), 4);
        assert!(selected.iter().all(|export| {
            export.head.unit == "main"
                && export.head.module == SessionModule::lib(generation).module_name()
        }));
        let inherited_owner = ExactModuleIdentity {
            unit: inherited.receipt().reserved().unit.clone(),
            module: inherited.module_name().to_owned(),
        };
        let include = view.include_paths(effects.include_paths());
        let wanted = selected
            .iter()
            .map(|export| export.head.clone())
            .collect::<Vec<_>>();
        let narrowed_facade = source_action(&mut session, &scope_lease, |session, settlement| {
            session.select_facade_exact_exports(
                scope,
                &facade,
                &wanted,
                &include,
                root.path(),
                settlement,
            )
        })
        .unwrap()
        .unwrap();
        let narrowed = narrowed_facade.projection();
        let mut wrong = wanted[0].clone();
        wrong.unit = "foreign".into();
        assert!(
            matches!(source_action(&mut session, &scope_lease, |session, settlement| {
            session.select_facade_exact_exports(scope, &facade, &[wrong.clone()], &include, root.path(), settlement)
        }), Err(ExactFacadeError::UnselectedExport(identity)) if identity == wrong)
        );
        assert_eq!(narrowed.receipt().exports(), selected);
        assert_eq!(
            narrowed.receipt().instances(),
            inherited.receipt().instances()
        );
        assert_eq!(
            narrowed.receipt().family_closure(),
            inherited.receipt().family_closure()
        );
        assert_ne!(narrowed.module_name(), inherited.module_name());
        let nested_root = narrowed
            .context()
            .lexical_graph()
            .iter()
            .find(|node| node.owner.module == narrowed.module_name())
            .unwrap();
        assert_eq!(nested_root.imports, vec![inherited_owner]);

        let reference = narrowed.composition().selected_facade_reference().unwrap();
        let encoded = serde_json::to_value(&reference).unwrap();
        let decoded: tidepool_toolchain::declaration_join::SelectedFacadeReference =
            serde_json::from_value(encoded.clone()).unwrap();
        assert_eq!(decoded, reference);
        decoded.validate_in(narrowed.context()).unwrap();
        for field in ["artifact", "selection"] {
            let mut mutated = encoded.clone();
            mutated["binding"][field] = serde_json::to_value([17u8; 32]).unwrap();
            let changed: tidepool_toolchain::declaration_join::SelectedFacadeReference =
                serde_json::from_value(mutated).unwrap();
            assert!(
                changed.validate_in(narrowed.context()).is_err(),
                "{field} must retain exact binding identity"
            );
        }
        let mut mutated = encoded.clone();
        mutated["lexical"]["imports"] = serde_json::json!([]);
        let changed: tidepool_toolchain::declaration_join::SelectedFacadeReference =
            serde_json::from_value(mutated).unwrap();
        assert!(changed.validate_in(narrowed.context()).is_err());
        assert!(reference
            .validate_in(&ExactDeclarationContext::empty())
            .is_err());

        // A generation-zero notebook selects the narrowed facade, not every
        // facade retained as a dependency. The actual durable writer/reader
        // must preserve that choice before any local declaration exists.
        let captured = session.mint_isolated_scope();
        session
            .adopt_initial_notebook_facades(captured, vec![narrowed.clone()])
            .unwrap();
        let captured_key = session.scope_version(captured);
        session
            .adopt_initial_notebook_facades(captured, vec![narrowed.clone(), narrowed.clone()])
            .unwrap();
        assert_eq!(session.scope_version(captured), captured_key);
        assert!(matches!(
            session.adopt_initial_notebook_facades(captured, vec![inherited.clone()]),
            Err(crate::session::SessionError::InitialNotebookFacadesChanged)
        ));
        let captured_owner = crate::session::RecoveryPublicOwner::new(
            &tidepool_repr::ActorPath::parse("root/captured-facades").unwrap(),
            1,
        )
        .unwrap();
        session
            .initialize_durable_public_scope(captured_owner.clone(), captured)
            .unwrap();
        let expected_imports = crate::session::SourceImports::from_specs([narrowed.module_name()]);
        assert_eq!(
            session.lib().workbench_imports_in(captured),
            expected_imports
        );
        assert_eq!(
            session.lib().scope_tip(captured),
            tidepool_repr::Generation(0)
        );
        let reopen_captured = || {
            let reopened_store = crate::session::recovery_test_fixture::RecoveryFixture::reopen(
                recovery.owner.clone(),
            );
            let mut reopened_lib = SessionLib::open(SessionId(9917), root.path())
                .unwrap()
                .with_validation_include(effects.include_paths().to_vec());
            tidepool_testing::with_settlement(|settlement| {
                reopened_store.attach_root(&mut reopened_lib, settlement)
            })
            .unwrap();
            let mut reopened =
                PersistentSession::new(Some(reopened_lib), crate::DEFAULT_NURSERY_SIZE);
            let restored = reopened.recover_public_scope(&captured_owner).unwrap();
            (reopened, restored)
        };
        let (mut reopened, restored) = reopen_captured();
        assert_eq!(
            reopened.lib().scope_tip(restored),
            tidepool_repr::Generation(0)
        );
        assert_eq!(
            reopened.lib().workbench_imports_in(restored),
            expected_imports
        );
        assert_eq!(
            reopened.lib().initial_facades_in(restored),
            session.lib().initial_facades_in(captured),
        );
        assert_eq!(
            reopened
                .lib()
                .current_exact_context_in(restored)
                .unwrap()
                .semantic_sha256(),
            session
                .lib()
                .current_exact_context_in(captured)
                .unwrap()
                .semantic_sha256(),
        );
        let replacement = reopened.mint_notebook_scope_with_lease(None).unwrap();
        assert!(reopened
            .lib()
            .workbench_imports_in(replacement.scope())
            .specs()
            .is_empty());
        assert!(reopened
            .lib()
            .current_exact_context_in(replacement.scope())
            .is_none());

        let reopened_context = reopened.lib().current_exact_context_in(restored).unwrap();
        use crate::session::resident::world_cell_test_support::{
            assert_world_expression, bootstrap_public_world_for, execute_fixture_cell_for,
            observation_scaffold, observe_declaration_facade_for, source_action_with_original,
            FixtureOutput, InputRecipe,
        };
        use crate::session::{
            CertifiedDeclarationPublication, ExecutionPublication, PublicManifestCommit,
            PublicationDecision, ResidentSession, SessionRunContext,
        };
        let lease = reopened.adopt_initial_notebook_scope(restored).unwrap();
        let mut resident =
            ResidentSession::from_persistent_for_test(frunk::HNil, FixtureOutput, reopened);
        resident
            .set_run_context(SessionRunContext {
                lexical_scope: restored,
                ..SessionRunContext::ROOT
            })
            .unwrap();
        bootstrap_public_world_for(&mut resident, &recipe, &lease, Some(&captured_owner));
        let execution = Arc::new(
            source_action_with_original(
                &mut resident,
                lease.original_source().clone(),
                |resident, _| resident.begin_durable_private_execution(&captured_owner, restored),
            )
            .unwrap(),
        );
        execute_fixture_cell_for(
            &mut resident,
            &lease,
            &recipe,
            &execution,
            "fromInstalled :: Kept -> Int\nfromInstalled = keptNumber",
        );
        let frozen = resident.freeze_private_execution(&execution).unwrap();
        let certified = source_action_with_original(
            &mut resident,
            lease.original_source().clone(),
            |resident, report| {
                let ExecutionPublication::Declarations(declaration) = resident
                    .restage_execution_publication(captured_owner.clone(), frozen)
                    .unwrap()
                else {
                    panic!("completed local declaration must stage a declaration publication");
                };
                declaration.certify(report)
            },
        )
        .unwrap();
        let CertifiedDeclarationPublication::Accepted(accepted) = certified else {
            panic!("installed facade must survive paired declaration publication");
        };
        let local = accepted.reserved_generation();
        assert!(matches!(
            resident
                .attempt_public_manifest(accepted.stage().unwrap(), &PublicationDecision::new())
                .map(crate::session::settled_manifest_attempt)
                .unwrap(),
            PublicManifestCommit::Durable
        ));
        assert_eq!(
            resident
                .public_visibility_snapshot_in(restored)
                .unwrap()
                .declaration_tip(),
            local
        );
        resident.retire_scope(execution.private_scope());
        let parent_original = |context: &ExactDeclarationContext| {
            context
                .recovery_products()
                .into_iter()
                .find(|product| {
                    product.owner().unit == "main"
                        && product.owner().module == SessionModule::lib(generation).module_name()
                })
                .expect("the selected facade retains the original parent")
        };
        let sender = parent_original(narrowed.context());
        let receiving = parent_original(
            resident
                .compile_view_in(restored)
                .unwrap()
                .exact_declaration_context()
                .unwrap(),
        );
        assert_eq!(sender.owner(), receiving.owner());
        assert!(sender.source_admission().is_some());
        assert!(receiving.source_admission().is_none());
        let scaffold = observation_scaffold(&recipe, vec![narrowed.module_name().to_owned()])
            .with_declaration_projections(vec![narrowed.composition().clone()])
            .unwrap();
        assert_world_expression(
            &mut resident,
            &lease,
            &recipe,
            &Arc::new(scaffold),
            "fromInstalled (Kept 41)",
            "Int",
        );
        observe_declaration_facade_for(&mut resident, &recipe, &lease, Some(narrowed));
        let overlapping = Arc::new(
            source_action_with_original(
                &mut resident,
                lease.original_source().clone(),
                |resident, _| resident.begin_durable_private_execution(&captured_owner, restored),
            )
            .unwrap(),
        );
        execute_fixture_cell_for(&mut resident, &lease, &recipe, &overlapping,
            "if fromInstalled (Kept 41) == 42 then pure () else error \"wrong installed facade result\"");
        resident.retire_scope(overlapping.private_scope());
        drop(resident);
        let (mut after_local, recovered_local) = reopen_captured();
        assert_eq!(after_local.lib().scope_tip(recovered_local), local);
        assert_eq!(
            after_local
                .lib()
                .initial_facades_in(recovered_local)
                .unwrap()
                .references(),
            std::slice::from_ref(&reference)
        );
        assert_eq!(
            after_local.lib().workbench_imports_in(recovered_local),
            expected_imports
        );
        let local_tip = after_local
            .lib()
            .current_recovered_declaration_in(recovered_local)
            .unwrap();
        assert!(local_tip
            .source_surface()
            .roots()
            .contains(reference.owner()));
        assert!(
            local_tip
                .source_surface()
                .roots()
                .iter()
                .all(|root| root.module != inherited.module_name()),
            "the full facade is a dependency of the installed root, not an installed root"
        );
        let recovered_lease = after_local
            .adopt_initial_notebook_scope(recovered_local)
            .unwrap();
        let execution = begin_state_fixture_execution(&mut after_local, &recovered_lease, &recipe);
        let applied = declare_state_fixture_cell(
            &mut after_local,
            &execution,
            &recipe,
            "appliedInstalled :: Int\nappliedInstalled = fromInstalled (Kept 41)",
        );
        let hidden = "excludedInstalled :: Hidden -> Int\nexcludedInstalled _ = 0";
        let Err(crate::CompileError::Diagnostics(diagnostics)) =
            check_state_fixture_cell(&mut after_local, &execution, &recipe, hidden)
        else {
            panic!("the full parent's hidden type must be rejected with compiler diagnostics");
        };
        assert!(
            diagnostics.iter().any(|diagnostic| {
                diagnostic.message.to_lowercase().contains("not in scope")
                    && diagnostic.message.contains("Hidden")
            }),
            "{diagnostics:?}"
        );
        assert_eq!(
            after_local.lib().scope_tip(execution.private_scope()),
            applied
        );
        assert_eq!(after_local.lib().scope_tip(recovered_local), local);

        let source = include_str!("fixtures/inherited-facade-subset-consumer.hs")
            .replace("DECLARATION_FACADE_MODULE", narrowed.module_name());
        let invocation = CompileInvocation {
            source: &source,
            targets: &[crate::session::PREPARED_SCAFFOLD_TARGET],
            include: &include,
            fallback_module_name: "InheritedFacadeConsumer",
        };
        for hidden in ["otherKept Fresh", "privateOtherDefault 40"] {
            let rejected = source.replace("runHidden Fresh", hidden);
            let result = tidepool_testing::with_settlement(|settlement| {
                compile_invocation_in_context(
                    &CompileInvocation {
                        source: &rejected,
                        ..invocation
                    },
                    Arc::clone(&reopened_context),
                    |_, _, _| {},
                    settlement,
                )
            });
            assert!(
                matches!(result, Err(crate::CompileError::Diagnostics(diagnostics))
                if diagnostics.iter().any(|d| d.message.contains(hidden.split_whitespace().next().unwrap()) && d.message.to_lowercase().contains("not in scope")))
            );
        }
        let compiled = tidepool_testing::with_settlement(|settlement| {
            crate::finish_runtime_targets(
                scope_lease
                    .with_source_compiler_transaction(
                        tidepool_toolchain::artifacts::CompileWorkload::Foreground,
                        crate::CompilerTransactionCancellation::new(),
                        None,
                        settlement,
                        |owner, report| {
                            crate::prepare_runtime_targets_in_context(
                                owner,
                                &invocation,
                                Arc::clone(&reopened_context),
                                |_, _, _| {},
                                report,
                            )
                        },
                    )
                    .unwrap(),
            )
        })
        .unwrap();
        let value = compiled
            .run(
                crate::session::PREPARED_SCAFFOLD_TARGET,
                crate::DEFAULT_NURSERY_SIZE,
                &mut frunk::HNil,
                &(),
                |_| {},
            )
            .unwrap();
        assert_eq!(value.to_json(), serde_json::json!(42));

        let refused_source = source.replace(
            "keptNumber (Kept (41 :: KeptPayload Bool))",
            "hiddenNumber (Hidden (41 :: HiddenPayload Bool))",
        );
        let refused = tidepool_testing::with_settlement(|settlement| {
            crate::finish_runtime_targets(
                scope_lease
                    .with_source_compiler_transaction(
                        tidepool_toolchain::artifacts::CompileWorkload::Foreground,
                        crate::CompilerTransactionCancellation::new(),
                        None,
                        settlement,
                        |owner, report| {
                            crate::prepare_runtime_targets_in_context(
                                owner,
                                &CompileInvocation {
                                    source: &refused_source,
                                    ..invocation
                                },
                                Arc::clone(&reopened_context),
                                |_, _, _| {},
                                report,
                            )
                        },
                    )
                    .unwrap(),
            )
        });
        assert!(
            matches!(
                &refused,
                Err(crate::RuntimeError::Compile(
                    crate::CompileError::Diagnostics(_)
                ))
            ),
            "{:?}",
            refused.err()
        );
        // Selection controls the default surface. Explicit access to an already
        // captured interface remains valid in the trusted source environment.
        let explicit_source =
            refused_source.replace(narrowed.module_name(), inherited.module_name());
        let explicit = tidepool_testing::with_settlement(|settlement| {
            crate::finish_runtime_targets(
                scope_lease
                    .with_source_compiler_transaction(
                        tidepool_toolchain::artifacts::CompileWorkload::Foreground,
                        crate::CompilerTransactionCancellation::new(),
                        None,
                        settlement,
                        |owner, report| {
                            crate::prepare_runtime_targets_in_context(
                                owner,
                                &CompileInvocation {
                                    source: &explicit_source,
                                    ..invocation
                                },
                                Arc::clone(narrowed.context()),
                                |_, _, _| {},
                                report,
                            )
                        },
                    )
                    .unwrap(),
            )
        })
        .unwrap();
        let value = explicit
            .run(
                crate::session::PREPARED_SCAFFOLD_TARGET,
                crate::DEFAULT_NURSERY_SIZE,
                &mut frunk::HNil,
                &(),
                |_| {},
            )
            .unwrap();
        assert_eq!(value.to_json(), serde_json::json!(141));

        let original_source = refused_source.replace(
            narrowed.module_name(),
            &SessionModule::lib(generation).module_name(),
        );
        let refused = tidepool_testing::with_settlement(|settlement| {
            compile_invocation_in_context(
                &CompileInvocation {
                    source: &original_source,
                    ..invocation
                },
                Arc::clone(narrowed.context()),
                |_, _, _| {},
                settlement,
            )
        });
        assert!(
            matches!(&refused, Err(crate::CompileError::InputRejected(_))),
            "{:?}",
            refused.err()
        );
        assert!(scope_lease
            .source_admission()
            .fence()
            .unwrap()
            .retire(
                crate::session::NotebookGenerationId::INITIAL
                    .next()
                    .unwrap(),
            )
            .is_ok());
        assert!(session.bindings().is_live(scope));
        source_action(&mut session, &scope_lease, |session, _| {
            let native_ends = std::cell::Cell::new(0);
            let mut observe = |_| native_ends.set(native_ends.get() + 1);
            assert!(matches!(
                session.materialize_facade(&full_surface, &view, &mut observe),
                Err(ExactFacadeError::Projection(
                    crate::session::SessionError::SourceAdmission(
                        crate::session::SourceAdmissionError::Closed {
                            phase: crate::session::SourceAdmissionPhase::Retired { .. },
                            ..
                        }
                    )
                ))
            ));
            assert!(matches!(
                session.select_facade_exact_exports(
                    scope,
                    &facade,
                    &wanted,
                    &include,
                    root.path(),
                    &mut observe
                ),
                Err(ExactFacadeError::Projection(
                    crate::session::SessionError::SourceAdmission(
                        crate::session::SourceAdmissionError::Closed {
                            phase: crate::session::SourceAdmissionPhase::Retired { .. },
                            ..
                        }
                    )
                ))
            ));
            let unchanged = session
                .select_facade_exact_exports(
                    scope,
                    &facade,
                    &all,
                    &include,
                    root.path(),
                    &mut observe,
                )
                .unwrap()
                .unwrap();
            assert!(Arc::ptr_eq(inherited, unchanged.projection()));
            assert!(session
                .select_facade_exact_exports(
                    scope,
                    &facade,
                    &[],
                    &include,
                    root.path(),
                    &mut observe
                )
                .unwrap()
                .is_none());
            let mut foreign_view = view.clone();
            foreign_view.session = SessionId(999_917);
            assert!(matches!(
                session.materialize_facade(&full_surface, &foreign_view, &mut observe),
                Err(ExactFacadeError::WrongSession { .. })
            ));
            assert!(
                matches!(session.select_facade_exact_exports(scope, &facade, &[wrong.clone()], &include, root.path(), &mut observe), Err(ExactFacadeError::UnselectedExport(identity)) if identity == wrong)
            );
            assert_eq!(
                native_ends.get(),
                0,
                "retired refusals and pure reads must precede compiler effects"
            );
        });
    }

    #[test]
    fn empty_export_selection_never_creates_a_facade() {
        let root = tempfile::tempdir().unwrap();
        let lib = crate::session::SessionLib::open(SessionId(8), root.path()).unwrap();
        for heads in [&[][..], &["", "  "][..]] {
            assert!(matches!(
                lib.exact_exports_in(ScopeId::ROOT, heads),
                Err(ExactExportError::EmptySelection)
            ));
        }
        assert!(matches!(
            lib.exact_exports_in(ScopeId::ROOT, &["Missing"]),
            Err(ExactExportError::UnknownExport { scope: ScopeId::ROOT, name }) if name == "Missing"
        ));
    }
}
