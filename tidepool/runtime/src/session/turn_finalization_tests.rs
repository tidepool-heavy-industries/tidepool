use super::world_cell_test_support::{
    bootstrap_world_for, plan_fixture_cell_for, source_action_with_original, InputRecipe,
};
use super::*;
use tidepool_bridge_derive::FromHaskell;
use tidepool_effect::dispatch::{EffectContext, EffectHandler, Response};
use tidepool_testing::effect_surface::TestEffectSurface;

#[derive(Clone, Default)]
struct TestOutput(tidepool_mcp::CapturedOutput);

impl OutputSink for TestOutput {
    fn drain(&self) -> Vec<String> {
        self.0.drain()
    }

    fn snapshot(&self) -> Vec<String> {
        self.0.snapshot()
    }
}
#[derive(FromHaskell)]
enum ConsoleRequest {
    Print(String),
}

struct ConsoleHandler;

impl EffectHandler<TestOutput> for ConsoleHandler {
    type Request = ConsoleRequest;

    fn handle(
        &mut self,
        request: ConsoleRequest,
        context: &EffectContext<'_, TestOutput>,
    ) -> Result<Response, EffectError> {
        let ConsoleRequest::Print(text) = request;
        context.user().0.push(text);
        context.respond(())
    }
}

#[test]
fn capture_refusal_retains_actual_output_without_publishing_values() {
    use crate::session::{ModuleEnv, SessionLib};
    tidepool_testing::eval_harness::require_extract();
    let effects = TestEffectSurface::minimal(&[tidepool_mcp::console_decl()]).unwrap();
    let recipe = InputRecipe::capture(
        effects.preamble().into(),
        effects.row().into(),
        effects.include_paths().to_vec(),
    );
    let mut budget = 8;
    for refused in [false, true] {
        let root = tempfile::tempdir().unwrap();
        let library = SessionLib::open(
            tidepool_repr::SessionId(1940 + u64::from(refused)),
            root.path(),
            ModuleEnv::standalone_default(),
        )
        .unwrap()
        .with_validation_include(recipe.include.clone());
        let output = TestOutput::default();
        let mut resident = ResidentSession::unbootstrapped(
            frunk::hlist![ConsoleHandler],
            output.clone(),
            crate::DEFAULT_NURSERY_SIZE,
            Some(library),
        );
        let public = resident.mint_notebook_scope_with_lease(None).unwrap();
        resident
            .set_run_context(SessionRunContext {
                lexical_scope: public.scope(),
                ..SessionRunContext::ROOT
            })
            .unwrap();
        bootstrap_world_for(&mut resident, &recipe, &public);
        // Establish the resource limit before the real issuer creates the scope.
        let anticipated = resident
            .state
            .exhaust_next_scope_public_visibility_budget(budget);
        let original = public.original_source().clone();
        let execution = Arc::new(
            source_action_with_original(&mut resident, original.clone(), |resident, _| {
                resident.begin_private_execution(public.scope())
            })
            .unwrap(),
        );
        assert_eq!(execution.private_scope(), anticipated);
        let initial = resident.public_visibility_snapshot_in(anticipated).unwrap();
        let public_before = resident
            .public_visibility_snapshot_in(public.scope())
            .unwrap();
        let work = plan_fixture_cell_for(
            &mut resident,
            &recipe,
            r#"retained <- do { send (Print "capture output λ"); pure (42 :: Int) }"#,
            execution.clone(),
        )
        .unwrap();
        let prepared = original
            .with_source_compiler_transaction(
                tidepool_toolchain::artifacts::CompileWorkload::Foreground,
                crate::CompilerTransactionCancellation::new(),
                None,
                |_| {},
                |owner, report| {
                    super::super::turn::prepare_cell_program_admitted(owner, work, report)
                },
            )
            .unwrap();
        let (checked, program) =
            super::super::turn::finish_cell_program_admitted(prepared).unwrap();
        assert_eq!(checked.items.len(), 1);
        let prefix = resident.begin_cell_program(program).unwrap().unwrap();
        let admission =
            source_action_with_original(&mut resident, original.clone(), |resident, _| {
                resident.admit_checked_item(prefix.clone(), checked.checked_item(0).unwrap())
            })
            .unwrap();
        let super::super::turn::TurnResult::Bind {
            bound, compiled, ..
        } = super::super::turn::consume_cell_program_item(admission.clone()).unwrap()
        else {
            panic!("issued binding must execute");
        };
        assert_eq!(bound.len(), 1);
        resident
            .set_run_context(SessionRunContext {
                lexical_scope: anticipated,
                ..SessionRunContext::ROOT
            })
            .unwrap();
        let outcome =
            source_action_with_original(&mut resident, original.clone(), |resident, report| {
                resident.run_bind_with_sites(
                    &bound[0].name,
                    compiled.code(),
                    &bound[0],
                    admission.value_generation().unwrap(),
                    report,
                )
            });
        assert!(
            output.snapshot().is_empty(),
            "completion drains the handler sink"
        );
        let public_after = resident
            .public_visibility_snapshot_in(public.scope())
            .unwrap();
        assert_eq!(public_after.bindings, public_before.bindings);
        assert_eq!(
            public_after.source_selection,
            public_before.source_selection
        );
        assert_eq!(
            public_after.source_instances,
            public_before.source_instances
        );
        assert_eq!(public_after.declaration_tip, public_before.declaration_tip);
        assert_eq!(public_after.epoch, public_before.epoch);
        assert!(public_after.machine_incarnation.is_some());
        if refused {
            let mut error = outcome.expect_err("capture requires its final visibility advance");
            assert!(
                matches!(error, ResidentError::TurnFinalization { .. }),
                "{error:?}"
            );
            assert!(
                matches!(
                    &error,
                    ResidentError::TurnFinalization { source, .. }
                        if matches!(source.as_ref(), ResidentError::Session(SessionError::RecoveryManifest { .. }))
                ),
                "{error:?}"
            );
            assert_eq!(error.take_finalization_output(), ["capture output λ"]);
            assert!(error.take_finalization_output().is_empty());
            assert!(!error.to_string().contains("capture output λ"));
            assert_eq!(prefix.snapshot().compiler_prefix().next_item(), 0);
            assert!(resident.freeze_private_execution(&execution).is_err());
            assert_eq!(
                resident
                    .public_visibility_snapshot_in(anticipated)
                    .unwrap()
                    .bindings,
                initial.bindings
            );
            assert!(resident
                .state
                .bindings()
                .get(SessionVarId::from_extract(bound[0].var_id))
                .is_none());
            resident.settle_dropped_custody();
            assert!(resident.parked_holes().is_empty());
        } else {
            let ResidentOutcome::Completed { output, .. } = outcome.unwrap() else {
                panic!("valid capture must return its actual value");
            };
            assert_eq!(output, ["capture output λ"]);
            assert_eq!(prefix.snapshot().compiler_prefix().next_item(), 1);
            assert!(resident.freeze_private_execution(&execution).is_ok());
            let consumed = resident
                .public_visibility_snapshot_in(anticipated)
                .unwrap()
                .epoch
                - initial.epoch;
            assert!(consumed > 0 && consumed <= budget);
            budget = consumed - 1;
        }
    }
}
